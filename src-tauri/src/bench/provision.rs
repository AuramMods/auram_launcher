use super::{recipe::Catalog, stage, Runner};
use crate::{jobs::Job, pack::Packs, runtime::Versions, server, storage};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

const BRIDGE: &[u8] = include_bytes!("../../../assets/aurambench.zip");

fn unpack(root: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(BRIDGE))?;
    let index: Value = serde_json::from_reader(archive.by_name("bridge.json")?)?;
    ensure!(index["schema"] == 1, "Unsupported benchmark bridge");
    for (name, hash) in index["files"].as_object().context("Missing bridge index")? {
        let mut bytes = Vec::new();
        archive.by_name(name)?.read_to_end(&mut bytes)?;
        ensure!(
            hex::encode(Sha256::digest(&bytes)) == *hash,
            "Damaged benchmark component {name}"
        );
        let target = storage::safe_join(root, name)?;
        fs::create_dir_all(target.parent().context("Missing parent")?)?;
        fs::write(target, bytes)?;
    }
    Ok(())
}

pub fn catalog(pack: Option<&Path>, recipes: Option<PathBuf>) -> Result<Catalog> {
    if let Some(root) = recipes {
        return Catalog::read(&root);
    }
    if let Some(root) = pack {
        return Catalog::read(&root.join("performance/aurambench"));
    }
    let bundle = tempfile::tempdir()?;
    unpack(bundle.path())?;
    Catalog::read(&bundle.path().join("performance/aurambench"))
}

pub(super) fn visual_options(text: &str) -> BTreeMap<&str, &str> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(key, _)| {
            matches!(
                *key,
                "enableVsync"
                    | "fullscreen"
                    | "fullscreenResolution"
                    | "overrideWidth"
                    | "overrideHeight"
                    | "maxFps"
                    | "renderDistance"
                    | "simulationDistance"
                    | "graphicsMode"
                    | "renderClouds"
                    | "entityShadows"
                    | "entityDistanceScaling"
                    | "mipmapLevels"
                    | "prioritizeChunkUpdates"
                    | "ao"
                    | "particles"
                    | "betterBiomeBlendRadius"
                    | "biomeBlendRadius"
                    | "gamma"
                    | "guiScale"
                    | "bobView"
                    | "fov"
                    | "fovEffectScale"
                    | "screenEffectScale"
                    | "darknessEffectScale"
                    | "glintSpeed"
                    | "glintStrength"
                    | "damageTiltStrength"
                    | "hideLightningFlashes"
                    | "highContrast"
                    | "resourcePacks"
                    | "incompatibleResourcePacks"
            )
        })
        .collect()
}

fn graphics(game: &Path, copy: &Path) -> Result<()> {
    let installed = storage::safe_join(game, "options.txt")?;
    if installed.is_file() {
        let target = storage::safe_join(copy, "options.txt")?;
        let installed_text = fs::read_to_string(installed)?;
        let overrides = visual_options(&installed_text);
        let defaults = fs::read_to_string(&target)?;
        let mut merged = defaults
            .lines()
            .filter(|line| {
                !line
                    .split_once(':')
                    .is_some_and(|(name, _)| overrides.contains_key(name))
            })
            .map(str::to_owned)
            .collect::<Vec<_>>();
        merged.extend(
            overrides
                .into_iter()
                .map(|(key, value)| format!("{key}:{value}")),
        );
        fs::write(target, merged.join("\n"))?;
    }
    let mut names = vec![
        "config/auramflow.json".to_string(),
        "config/oculus.properties".into(),
        "config/embeddium-options.json".into(),
        "config/voxy-config.json".into(),
    ];
    if let Ok(entries) = fs::read_dir(storage::safe_join(game, "shaderpacks")?) {
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry.path().extension().is_some_and(|ext| ext == "txt")
            {
                names.push(format!(
                    "shaderpacks/{}",
                    entry.file_name().to_string_lossy()
                ));
            }
        }
    }
    for name in names {
        let source = storage::safe_join(game, &name)?;
        if source.is_file() {
            let target = storage::safe_join(copy, &name)?;
            fs::create_dir_all(target.parent().context("Missing graphics directory")?)?;
            fs::copy(source, target)?;
        }
    }
    Ok(())
}

impl Runner {
    pub async fn provision(&self, job: &Job) -> Result<tempfile::TempDir> {
        let layout = &self.runtime.layout;
        let packs = Packs::new(layout.clone(), self.runtime.net.clone());
        job.progress("bench", "Resolving benchmark pack", 0, 0);
        let installed = packs.installed()?;
        let tag = match self
            .settings
            .pack_version
            .clone()
            .or_else(|| installed.as_ref().map(|manifest| manifest.tag.clone()))
        {
            Some(tag) => tag,
            None => packs.release(None, job).await?,
        };
        let mut full = packs.manifest(tag.clone(), job).await?;
        full.files.retain(|name, _| {
            name.starts_with("minecraft/")
                || matches!(name.as_str(), "mmc-pack.json" | "server_config.conf")
        });
        let mut unique = BTreeMap::new();
        for (name, file) in &full.files {
            unique.insert(&file.sha, packs.download(&full, name, file)?);
        }
        job.progress("bench", format!("Verifying Auram {} files", tag.name), 0, 0);
        packs
            .ensure_source_downloads(&full, unique.into_values().collect(), None, job)
            .await?;
        let versions = Versions::read_file(&packs.file(&full, "mmc-pack.json", job).await?)?;
        let forge = server::ensure_server_runtime(&packs, &self.runtime, &versions, job).await?;
        let pending = tempfile::Builder::new()
            .prefix("bench-source-")
            .tempdir_in(&layout.root)?;
        let job = job.clone();
        tokio::task::spawn_blocking(move || {
            let root = pending.path();
            job.progress(
                "bench",
                "Assembling verified pack and graphics settings",
                0,
                0,
            );
            unpack(root)?;
            storage::write_json(&root.join("release.json"), &tag)?;
            for (name, file) in &full.files {
                job.check()?;
                let target = storage::safe_join(root, name)?;
                fs::create_dir_all(target.parent().context("Missing pack directory")?)?;
                fs::copy(packs.blob_path(file), target)
                    .with_context(|| format!("Copy pack input {name}"))?;
            }
            stage::copy_tree(
                &forge.join("libraries"),
                &root.join("server/libraries"),
                &job,
            )?;
            if installed
                .as_ref()
                .is_some_and(|manifest| manifest.tag.sha == tag.sha)
            {
                graphics(
                    &storage::safe_join(&packs.layout.root, "client/minecraft")?,
                    &root.join("minecraft"),
                )?;
            }
            Ok(pending)
        })
        .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlay_only_imports_graphics_and_keeps_pack_defaults() -> Result<()> {
        let player = tempfile::tempdir()?;
        let copy = tempfile::tempdir()?;
        let personal = "lastServer:private\nlang:fr_fr\nrenderDistance:20\nfullscreenResolution:1920x1080@120:24\n";
        fs::write(player.path().join("options.txt"), personal)?;
        let target = copy.path().join("options.txt");
        fs::write(&target, "lang:en_us\nrenderDistance:6\nparticles:1\n")?;
        graphics(player.path(), copy.path())?;
        let merged = fs::read_to_string(&target)?;
        assert_eq!(
            merged,
            "lang:en_us\nparticles:1\nfullscreenResolution:1920x1080@120:24\nrenderDistance:20"
        );
        assert_eq!(
            fs::read_to_string(player.path().join("options.txt"))?,
            personal
        );
        Ok(())
    }

    #[test]
    fn embedded_consumer_suite_is_three_minutes() -> Result<()> {
        let selection = catalog(None, None)?.resolve(&["consumer".into()], false)?;
        assert_eq!(
            selection.iter().map(|take| take.duration_ms).sum::<u64>(),
            180_000
        );
        Ok(())
    }
}
