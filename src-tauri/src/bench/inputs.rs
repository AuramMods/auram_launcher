use super::Run;
use crate::{
    jobs::Job,
    runtime::{file_sha256, Versions},
    storage,
};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use walkdir::WalkDir;

pub(super) fn inventory(root: &Path, job: &Job) -> Result<BTreeMap<String, String>> {
    let mut entries = BTreeMap::new();
    for entry in WalkDir::new(root).follow_root_links(false) {
        job.check()?;
        let entry = entry?;
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(entry.file_type().is_file(), "Cannot hash a link or device");
        let path = entry
            .path()
            .strip_prefix(root)?
            .to_str()
            .context("Non-UTF8 benchmark path")?
            .replace('\\', "/");
        entries.insert(path, file_sha256(entry.path())?);
    }
    Ok(entries)
}

pub(super) fn digest(entries: &BTreeMap<String, String>) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(entries)?)))
}

pub(super) fn record(run: &Run, root: &Path, versions: &Versions, job: &Job) -> Result<()> {
    job.progress("bench", "Recording benchmark inputs", 0, 0);
    let mut build = BTreeMap::new();
    let mut world = BTreeMap::new();
    for (path, hash) in inventory(root, job)? {
        if let Some(name) = path.strip_prefix("server/world/") {
            if name != "session.lock" {
                world.insert(name.to_owned(), hash);
            }
        } else if path.starts_with("client/") || path.starts_with("server/") {
            build.insert(path, hash);
        }
    }
    if (run.terrain.is_some() || run.author.is_some()) && run.snapshot.is_some() {
        world = inventory(&run.output.join("world"), job)?;
        world.remove("session.lock");
    }
    let mut probes = BTreeMap::new();
    if run.hidden && !run.headless {
        probes.insert("window", file_sha256(&run.assets.join("hidden.jar"))?);
        #[cfg(target_os = "macos")]
        probes.insert(
            "background",
            file_sha256(&run.assets.join("background.dylib"))?,
        );
    }
    let flow =
        storage::read_optional::<serde_json::Value>(&root.join("client/config/auramflow.json"))?;
    let world_hash = (!world.is_empty()).then(|| digest(&world)).transpose()?;
    if let Some(snapshot) =
        storage::read_optional::<serde_json::Value>(&run.output.join("snapshot.json"))?
    {
        if let Some(expected) = snapshot["worldSha256"].as_str() {
            ensure!(
                world_hash.as_deref() == Some(expected),
                "Snapshot contents changed since import"
            );
        }
    }
    let build_hash = digest(&build)?;
    let mut cpu = sysinfo::System::new();
    cpu.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
    let brand = cpu.cpus().first().map(|cpu| cpu.brand());
    let mut graphics = BTreeMap::new();
    for name in build.keys().filter(|name| {
        name.starts_with("client/shaderpacks/")
            && name.matches('/').count() == 2
            && name.ends_with(".txt")
            || matches!(
                name.as_str(),
                "client/config/oculus.properties"
                    | "client/config/embeddium-options.json"
                    | "client/config/voxy-config.json"
            )
    }) {
        let path = root.join(name);
        if path.metadata()?.len() <= 1_048_576 {
            graphics.insert(name, fs_text(&path)?);
        }
    }
    let visual_options = if run.headless {
        None
    } else {
        let options = fs_text(&root.join("client/options.txt"))?;
        Some(serde_json::to_value(super::provision::visual_options(
            &options,
        ))?)
    };
    let release = storage::read_optional::<serde_json::Value>(&run.pack.join("release.json"))?;
    storage::write_json(
        &run.output.join("inputs.json"),
        &json!({
            "schema":1, "versions":versions,"release":release,"buildSha256":build_hash,"files":build,"graphics":graphics,"options":visual_options,"cpu":brand,
            "seed":run.seed(),"worldSha256":world_hash,"probes":probes,"flow":flow,
            "excludedMods":["portalix","touch_n_motion","dynamic-fps"],
            "launcherVersion":env!("CARGO_PKG_VERSION"),"platform":std::env::consts::OS,"arch":std::env::consts::ARCH
        }),
    )?;
    if run.terrain.is_none() && run.author.is_none() {
        super::experiment::save(
            run,
            Some(super::experiment::Identity {
                build: build_hash,
                world: world_hash,
                settings: run.variant.settings,
            }),
        )?;
    }
    Ok(())
}

fn fs_text(path: &Path) -> Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::Arc};

    #[test]
    fn fingerprints_ignore_location_but_notice_changes() -> Result<()> {
        let job = Job::new("hash", &[], Arc::new(|_| {}));
        let first = tempfile::tempdir()?;
        let second = tempfile::tempdir()?;
        for directory in [first.path(), second.path()] {
            fs::write(directory.join("machine.jar"), b"factory")?;
        }
        let hash = |root| digest(&inventory(root, &job)?);
        assert_eq!(hash(first.path())?, hash(second.path())?);
        fs::write(first.path().join("machine.jar"), b"changed")?;
        assert_ne!(hash(first.path())?, hash(second.path())?);
        Ok(())
    }
}
