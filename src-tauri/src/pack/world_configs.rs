use super::{FileChange, Manifest, Packs};
use crate::{
    download::{Checksum, Download},
    jobs::Job,
    storage,
};
use anyhow::{bail, Context, Result};
use std::{collections::BTreeSet, fs, io, path::Path};

impl Packs {
    pub(super) fn plan_world_configs(
        &self,
        root: &Path,
        desired: &Manifest,
        job: &Job,
        downloads: &mut Vec<Download>,
        changes: &mut Vec<FileChange>,
    ) -> Result<()> {
        let templates = desired
            .files
            .iter()
            .filter_map(|(source, file)| {
                let relative = source.strip_prefix("minecraft/defaultconfigs/")?;
                Some((source, relative, file))
            })
            .collect::<Vec<_>>();
        if templates.is_empty() {
            return Ok(());
        }
        let saves = storage::safe_join(root, "minecraft/saves")?;
        let worlds = match fs::read_dir(&saves) {
            Ok(worlds) => worlds,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).context("Read Minecraft saves"),
        };
        let mut scheduled = downloads
            .iter()
            .map(|item| item.target.clone())
            .collect::<BTreeSet<_>>();
        for world in worlds {
            job.check()?;
            let world = world?;
            if !world.file_type()?.is_dir() {
                continue;
            }
            let name = world.file_name();
            let name = name.to_str().context("Non-UTF8 save folder name")?;
            for (source, relative, file) in &templates {
                job.check()?;
                let destination = format!("minecraft/saves/{name}/serverconfig/{relative}");
                let target = storage::safe_join(root, &destination)?;
                match fs::metadata(&target) {
                    Ok(meta) if meta.is_file() => {
                        if Checksum::GitBlob(file.sha.clone()).verify(&target)?
                            && self
                                .signed_checksum(desired, source, file)
                                .is_none_or(|hash| {
                                    Checksum::Sha256(hash).verify(&target).unwrap_or(false)
                                })
                        {
                            continue;
                        }
                    }
                    Ok(_) => bail!(
                        "Save config destination is not a file: {}",
                        target.display()
                    ),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error).with_context(|| format!("Read {destination}")),
                }
                let blob = self.blob_path(file);
                if scheduled.insert(blob.clone()) {
                    let item = self.download(desired, source, file)?;
                    if !crate::download::Downloader::valid_local(&item)? {
                        self.reuse_owned(root, Some(desired), &item, job)?;
                    }
                    downloads.push(item);
                }
                changes.push((destination, Some(blob)));
            }
        }
        Ok(())
    }
}
