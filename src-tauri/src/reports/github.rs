use super::images::ImageFile;
use anyhow::{bail, ensure, Context, Result};
use git2::{
    build::RepoBuilder, Cred, CredentialType, FetchOptions, PushOptions, RemoteCallbacks,
    RemoteRedirect, Signature,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::{ErrorKind, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

const ISSUES: &str = "repos/AuramMods/Auram/issues";

// Finder-launched apps may lack Homebrew in PATH. Try the executable itself
// in each absolute directory, including the usual desktop installer locations.
fn gh(args: &[&str], input: Option<&Value>) -> Result<String> {
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .filter(|p| p.is_absolute())
        .collect();
    #[cfg(target_os = "macos")]
    paths.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    #[cfg(windows)]
    {
        for key in ["ProgramFiles", "LOCALAPPDATA"] {
            if let Some(dir) = std::env::var_os(key) {
                let dir = PathBuf::from(dir);
                paths.push(dir.join("GitHub CLI"));
                paths.push(dir.join("Microsoft/WinGet/Links"));
            }
        }
    }
    let exe = if cfg!(windows) { "gh.exe" } else { "gh" };
    for directory in paths {
        let mut cmd = Command::new(directory.join(exe));
        cmd.args(args)
            .current_dir(std::env::temp_dir())
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_HOST", "github.com")
            .env_remove("GH_DEBUG")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e).context("Start GitHub CLI"),
        };
        // Always collect stderr, including when gh exits before reading stdin.
        let sent = if let Some(body) = input {
            let mut stdin = child.stdin.take().context("Open GitHub CLI input")?;
            stdin.write_all(&serde_json::to_vec(body)?)
        } else {
            Ok(())
        };
        let output = child.wait_with_output()?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr);
            bail!(
                "GitHub CLI: {}\nTo sign in, run gh auth login --hostname github.com.",
                detail.trim()
            );
        }
        sent?;
        return Ok(String::from_utf8(output.stdout)?.trim().to_owned());
    }
    bail!("Install GitHub CLI from https://cli.github.com, then run gh auth login --hostname github.com and retry.")
}

pub fn create_issue(issue: Value) -> Result<u64> {
    gh(
        &[
            "api", ISSUES, "--method", "POST", "--input", "-", "--jq", ".number",
        ],
        Some(&issue),
    )?
    .parse()
    .context("Read the submitted issue number")
}

// Only used after an interrupted/failed submission. REST pagination sees the
// issue immediately without waiting for the GitHub search index to catch up.
pub fn find_issue(marker: &str) -> Result<Option<u64>> {
    let login = gh(&["api", "user", "--jq", ".login"], None)?;
    let filter = format!(r#".[] | select((.body // "") | contains("{marker}")) | .number"#);
    gh(
        &[
            "api",
            ISSUES,
            "--paginate",
            "--method",
            "GET",
            "-f",
            &format!("creator={login}"),
            "-f",
            "state=all",
            "-F",
            "per_page=100",
            "--jq",
            &filter,
        ],
        None,
    )?
    .lines()
    .next()
    .map(str::parse)
    .transpose()
    .context("Recover the submitted issue number")
}

#[derive(Deserialize)]
struct Gist {
    id: String,
    owner: Owner,
}
#[derive(Deserialize)]
struct Owner {
    login: String,
}

pub fn upload(images: &[ImageFile]) -> Result<Vec<String>> {
    let token = gh(&["auth", "token", "--hostname", "github.com"], None)?;
    let seed = json!({"public":false,"description":"Auram report screenshots","files":{"README.md":{"content":"Screenshots attached to an Auram pack issue."}}});
    let gist: Gist = serde_json::from_str(&gh(&["api","gists","--method","POST","--input","-"], Some(&seed))
        .context("Create the screenshot Gist. For Gist access, run gh auth refresh -h github.com -s gist")?)?;
    ensure!(
        !gist.id.is_empty() && gist.id.bytes().all(|c| c.is_ascii_hexdigit()),
        "Unexpected GitHub Gist ID"
    );
    match push_images(&gist, &token, images) {
        Ok(urls) => Ok(urls),
        Err(error) => {
            let cleanup = gh(
                &["api", &format!("gists/{}", gist.id), "--method", "DELETE"],
                None,
            );
            if cleanup.is_err() {
                bail!(
                    "{error:#}. An unfinished Gist remains at https://gist.github.com/{}",
                    gist.id
                );
            }
            Err(error).context("Upload screenshots")
        }
    }
}

fn callbacks<'a>(url: &'a str, token: &'a str) -> RemoteCallbacks<'a> {
    let mut callbacks = RemoteCallbacks::new();
    let mut tried = false;
    callbacks.credentials(move |remote, _, allowed| {
        if !tried && remote == url && allowed.contains(CredentialType::USER_PASS_PLAINTEXT) {
            tried = true;
            Cred::userpass_plaintext("x-access-token", token)
        } else {
            Err(git2::Error::from_str(
                "GitHub did not accept the Gist credential",
            ))
        }
    });
    callbacks.push_update_reference(|_, status| match status {
        Some(reason) => Err(git2::Error::from_str(reason)),
        None => Ok(()),
    });
    callbacks
}

fn push_images(gist: &Gist, token: &str, images: &[ImageFile]) -> Result<Vec<String>> {
    let local = tempfile::tempdir()?;
    let url = format!("https://gist.github.com/{}.git", gist.id);
    let mut fetch = FetchOptions::new();
    fetch
        .follow_redirects(RemoteRedirect::None)
        .remote_callbacks(callbacks(&url, token));
    let repo = RepoBuilder::new()
        .bare(true)
        .fetch_options(fetch)
        .clone(&url, local.path())?;
    let head = repo.head()?;
    let branch = head.name()?;
    let parent = head.peel_to_commit()?;
    let mut tree = repo.treebuilder(Some(&parent.tree()?))?;
    for image in images {
        tree.insert(&image.filename, repo.blob(&image.bytes)?, 0o100644)?;
    }
    let signature = Signature::now("Auram Launcher", "launcher@users.noreply.github.com")?;
    let commit = repo.commit(
        Some(branch),
        &signature,
        &signature,
        "Attach screenshots",
        &repo.find_tree(tree.write()?)?,
        &[&parent],
    )?;
    let mut push = PushOptions::new();
    push.follow_redirects(RemoteRedirect::None)
        .remote_callbacks(callbacks(&url, token));
    repo.remote_anonymous(&url)?
        .push(&[format!("{branch}:{branch}")], Some(&mut push))?;
    Ok(images
        .iter()
        .map(|image| {
            format!(
                "https://gist.githubusercontent.com/{}/{}/raw/{}/{}",
                gist.owner.login, gist.id, commit, image.filename
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    // Opt-in integration probe publishes only a generated pixel and removes its Gist.
    #[test]
    #[ignore = "requires an authenticated GitHub CLI with Gist access"]
    fn live_gist_preserves_image_bytes() {
        let bytes = include_bytes!("../../icons/32x32.png").to_vec();
        let urls = upload(&[ImageFile {
            filename: "screenshot-1.png".into(),
            bytes: bytes.clone(),
        }])
        .unwrap();
        let url = url::Url::parse(&urls[0]).unwrap();
        let gist = url.path_segments().unwrap().nth(1).unwrap();
        let result = tokio::runtime::Runtime::new().unwrap().block_on(async {
            reqwest::get(url.as_str())
                .await?
                .error_for_status()?
                .bytes()
                .await
        });
        gh(
            &["api", &format!("gists/{gist}"), "--method", "DELETE"],
            None,
        )
        .unwrap();
        assert_eq!(result.unwrap().as_ref(), bytes);
    }
}
