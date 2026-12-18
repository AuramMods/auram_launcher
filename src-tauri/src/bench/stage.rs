use super::Run;
use crate::{jobs::Job, server::ServerConfig, storage};
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub(super) fn snapshot_lease(snapshot: &Path) -> Result<fs::File> {
    let lease = fs::File::open(storage::safe_join(snapshot, "run.lock")?)
        .context("Use an AuramBench snapshot directory")?;
    lease
        .try_lock_shared()
        .context("Snapshot is still being prepared")?;
    super::recovery::children_stopped(snapshot)?;
    Ok(lease)
}

pub(super) fn copy_tree(source: &Path, target: &Path, job: &Job) -> Result<()> {
    for entry in WalkDir::new(source).follow_root_links(false) {
        job.check()?;
        let entry = entry?;
        let dest = target.join(entry.path().strip_prefix(source)?);
        if entry.file_type().is_dir() {
            fs::create_dir_all(dest)?;
        } else {
            ensure!(
                entry.file_type().is_file(),
                "Not a regular file: {}",
                entry.path().display()
            );
            fs::copy(entry.path(), &dest)
                .with_context(|| format!("Copy {}", entry.path().display()))?;
        }
    }
    Ok(())
}

fn module(assets: &Path) -> Result<PathBuf> {
    let mut release = None;
    for entry in fs::read_dir(assets).context("Open benchmark runtime")? {
        let entry = entry?;
        let filename = entry.file_name();
        let name = filename.to_string_lossy();
        if name.starts_with("AuramBench-") && name.ends_with(".jar") {
            ensure!(
                entry.file_type()?.is_file(),
                "Invalid benchmark jar: {name}"
            );
            ensure!(release.is_none(), "Multiple AuramBench release jars");
            release = Some(entry.path());
        }
    }
    release.context("Missing AuramBench release jar")
}

pub(super) fn stage(run: &Run, root: &Path, job: &Job) -> Result<()> {
    let source = run.pack.join("minecraft");
    let host = root.join("server");
    let game = root.join("client");
    if let Some(snapshot) = &run.snapshot {
        let _lease = snapshot_lease(snapshot)?;
        let meta: serde_json::Value =
            storage::read_json(&storage::safe_join(snapshot, "inputs.json")?)?;
        ensure!(
            meta["seed"] == run.seed(),
            "Snapshot and scenario seeds differ"
        );
        let dest = if run.terrain.is_some() || run.author.is_some() {
            run.output.join("world")
        } else {
            let summary: serde_json::Value =
                storage::read_json(&storage::safe_join(snapshot, "summary.json")?)?;
            ensure!(
                summary["status"] == "complete",
                "Resume terrain preparation before benchmarking this snapshot"
            );
            storage::write_json(
                &run.output.join("snapshot.json"),
                &serde_json::json!({"completion":summary["completion"],"worldSha256":summary["worldSha256"],"archiveSha256":summary["archiveSha256"],"buildSha256":meta["buildSha256"]}),
            )?;
            host.join("world")
        };
        let source = storage::safe_join(snapshot, "world")?.canonicalize()?;
        ensure!(
            !dest.starts_with(&source),
            "Output must be outside the snapshot"
        );
        fs::File::open(source.join("level.dat")).context("Snapshot is missing level.dat")?;
        copy_tree(&source, &dest, job)?;
    }
    let config: ServerConfig =
        toml::from_str(&fs::read_to_string(run.pack.join("server_config.conf"))?)?;
    copy_tree(
        &run.pack.join("server/libraries"),
        &host.join("libraries"),
        job,
    )?;
    for include in &config.inclusions {
        let folder = storage::safe_join(&source, &include.source)?;
        if include.source != "mods" && folder.is_dir() {
            copy_tree(&folder, &host.join(&include.source), job)?;
        }
    }
    for name in [
        "config",
        "defaultconfigs",
        "kubejs",
        "scripts",
        "shaderpacks",
        "globalresources",
        "resources",
        "resourcepacks",
        "oresourcepacks",
        "branding",
        "data",
        "fancymenu_data",
    ] {
        if run.headless || (name == "branding" && run.hidden) {
            continue;
        }
        if source.join(name).is_dir() {
            copy_tree(&source.join(name), &game.join(name), job)?;
        }
    }
    let bridge = module(&run.assets())?;
    for side in [&host, &game]
        .into_iter()
        .take(if run.headless { 1 } else { 2 })
    {
        fs::create_dir_all(side.join("mods"))?;
        fs::copy(&bridge, side.join("mods/AuramBench.jar")).context("Install AuramBench module")?;
    }
    let excludes = [
        "holdmyitems-",
        "softimprints-",
        "portalix-",
        "mc2_interactivefoliage-",
    ];
    for entry in fs::read_dir(source.join("mods"))? {
        job.check()?;
        let entry = entry?;
        let filename = entry.file_name();
        let name = filename.to_string_lossy().to_lowercase();
        if !name.ends_with(".jar")
            || name.starts_with("portalix-")
            || name.starts_with("touch_n_motion_")
        {
            continue;
        }
        ensure!(entry.file_type()?.is_file(), "Not a regular mod: {name}");
        if !run.headless && !name.starts_with("dynamic-fps-") {
            fs::copy(entry.path(), game.join("mods").join(&filename))?;
        }
        let matches = |prefixes: &[String]| {
            prefixes
                .iter()
                .any(|prefix| name.starts_with(&prefix.to_lowercase()))
        };
        if matches(&config.whitelist)
            || name.starts_with("guideme-")
            || !(matches(&config.client_mods)
                || excludes.iter().any(|prefix| name.starts_with(prefix)))
        {
            fs::copy(entry.path(), host.join("mods").join(filename))?;
        }
    }
    crate::server::write_eula(&host, run.accept_eula)?;
    if run.headless {
        return Ok(());
    }
    let options = fs::read_to_string(source.join("options.txt"))?;
    let mut forced = vec![
        ("pauseOnLostFocus", "false"),
        ("tutorialStep", "none"),
        ("onboardAccessibility", "false"),
        ("skipMultiplayerWarning", "true"),
        ("narrator", "0"),
        ("soundCategory_master", "0.0"),
    ];
    if run.hidden {
        forced.push(("fullscreen", "false"));
        fs::write(game.join("config/fml.toml"), "earlyWindowControl=false\n")?;
    }
    let existing = options.lines().filter(|line| {
        !forced
            .iter()
            .any(|(key, _)| line.split_once(':').is_some_and(|(name, _)| name == *key))
    });
    let settings = existing
        .map(str::to_owned)
        .chain(forced.iter().map(|(key, value)| format!("{key}:{value}")))
        .collect::<Vec<_>>();
    fs::write(game.join("options.txt"), settings.join("\n"))?;
    let forge = game.join("config/forge-client.toml");
    let text = if forge.exists() {
        fs::read_to_string(&forge)?
    } else {
        "[client]\nshowLoadWarnings=false\n".into()
    };
    fs::write(
        forge,
        regex::Regex::new(r"(?m)^(\s*showLoadWarnings\s*=\s*)true\b")?
            .replace_all(&text, "${1}false")
            .as_bytes(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn selects_one_versioned_release_without_loading_the_agent_as_a_mod() -> Result<()> {
        let runtime = tempfile::tempdir()?;
        let root = runtime.path();
        fs::write(root.join("hidden.jar"), [])?;
        assert!(module(root).is_err());
        let jar = root.join("AuramBench-1.2.3.jar");
        fs::write(&jar, [])?;
        assert_eq!(module(root)?, jar);
        fs::write(root.join("AuramBench-1.2.4.jar"), [])?;
        assert!(module(root).is_err());
        Ok(())
    }

    #[test]
    fn snapshot_excludes_writers_and_copies_are_independent() -> Result<()> {
        let base = tempfile::tempdir()?;
        let writer = fs::File::create_new(base.path().join("run.lock"))?;
        writer.try_lock()?;
        assert!(snapshot_lease(base.path()).is_err());
        writer.unlock()?;
        let _lease = snapshot_lease(base.path())?;
        let world = base.path().join("world");
        fs::create_dir(&world)?;
        fs::write(world.join("level.dat"), b"original")?;
        let target = base.path().join("copy");
        let job = Job::new("copy", &[], Arc::new(|_| {}));
        copy_tree(&world, &target, &job)?;
        fs::write(target.join("level.dat"), b"changed")?;
        assert_eq!(fs::read(world.join("level.dat"))?, b"original");
        job.cancel.cancel();
        assert!(copy_tree(&world, &target, &job).is_err());
        Ok(())
    }
}
