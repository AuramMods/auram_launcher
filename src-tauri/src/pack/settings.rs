use super::{source, FileChange, Manifest, PackFile, Packs};
use crate::{
    download::{Checksum, Downloader},
    jobs::Job,
    storage,
};
use anyhow::Result;
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

const JEI: &str = "minecraft/config/jei/jei-client.ini";
const EMBEDDIUM: &str = "minecraft/config/embeddium-options.json";
const OCULUS: &str = "minecraft/config/oculus.properties";

pub(super) type Overrides = BTreeMap<String, Vec<u8>>;

#[derive(Clone, Copy)]
pub(super) enum Format {
    Options,
    Shader,
    Ini,
    Json,
}

impl Format {
    pub(super) fn for_path(path: &str) -> Option<Self> {
        match path {
            "minecraft/options.txt" => Some(Self::Options),
            JEI => Some(Self::Ini),
            EMBEDDIUM => Some(Self::Json),
            OCULUS => Some(Self::Shader),
            _ if path.starts_with("minecraft/shaderpacks/")
                && !path.contains("/shaders/")
                && path.ends_with(".txt") =>
            {
                Some(Self::Shader)
            }
            _ => None,
        }
    }

    fn merge(self, base: &[u8], local: &[u8], target: &[u8]) -> Option<Vec<u8>> {
        if matches!(self, Self::Json) {
            let base: Value = serde_json::from_slice(base).ok()?;
            let mut current: Value = serde_json::from_slice(local).ok()?;
            let target: Value = serde_json::from_slice(target).ok()?;
            if !base.is_object() || !current.is_object() || !target.is_object() {
                return None;
            }
            let before = current.clone();
            merge_json(Some(&base), &mut current, Some(&target));
            return if current == before {
                Some(local.to_vec())
            } else {
                serde_json::to_vec_pretty(&current).ok()
            };
        }
        let base = Text::parse(self, std::str::from_utf8(base).ok()?)?;
        let local = std::str::from_utf8(local).ok()?;
        let target = Text::parse(self, std::str::from_utf8(target).ok()?)?;
        let current = Text::parse(self, local)?;
        let mut edits = BTreeMap::new();
        for (key, previous) in &base.values {
            if let Some(existing) = current.values.get(key) {
                if existing.value == previous.value {
                    match target.values.get(key) {
                        Some(new) if new.value == previous.value => continue,
                        new => edits.insert(existing.index, new.map(|line| line.raw)),
                    };
                }
            }
        }
        let mut additions = BTreeMap::<&str, Vec<&str>>::new();
        for (key, line) in &target.values {
            if !current.values.contains_key(key) && !base.values.contains_key(key) {
                additions.entry(key.0).or_default().push(line.raw);
            }
        }
        if edits.is_empty() && additions.is_empty() {
            return Some(local.as_bytes().to_vec());
        }
        let newline = if local.contains("\r\n") { "\r\n" } else { "\n" };
        let mut lines = Vec::new();
        let mut section = "";
        for (index, raw) in local.lines().enumerate() {
            if let Some(header) = current.sections.get(&index) {
                lines.extend(additions.remove(section).unwrap_or_default());
                section = header;
            }
            if let Some(line) = edits.get(&index).copied().unwrap_or(Some(raw)) {
                lines.push(line);
            }
        }
        lines.extend(additions.remove(section).unwrap_or_default());
        let mut output = lines.join(newline);
        for (header, extra) in additions {
            if !output.is_empty() {
                output.push_str(newline);
            }
            output.push_str(&format!("[{header}]{newline}{}", extra.join(newline)));
        }
        if !output.is_empty() {
            output.push_str(newline);
        }
        Some(output.into_bytes())
    }
}

struct Line<'text> {
    index: usize,
    raw: &'text str,
    value: &'text str,
}

#[derive(Default)]
struct Text<'text> {
    sections: BTreeMap<usize, &'text str>,
    values: BTreeMap<(&'text str, &'text str), Line<'text>>,
}

impl<'text> Text<'text> {
    fn parse(format: Format, text: &'text str) -> Option<Self> {
        let mut parsed = Self::default();
        let mut section = "";
        let delimiter = if matches!(format, Format::Options) {
            ':'
        } else {
            '='
        };
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(['#', '!', ';']) {
                continue;
            }
            if matches!(format, Format::Ini) && line.starts_with('[') {
                section = line.strip_prefix('[')?.strip_suffix(']')?.trim();
                parsed.sections.insert(index, section);
                continue;
            }
            let (name, value) = line.split_once(delimiter)?;
            let name = name.trim();
            if name.is_empty()
                || (matches!(format, Format::Shader)
                    && (name.contains('\\') || line.ends_with('\\')))
            {
                return None;
            }
            let item = Line {
                index,
                raw,
                value: value.trim(),
            };
            if parsed.values.insert((section, name), item).is_some() {
                return None;
            }
        }
        Some(parsed)
    }
}

fn merge_json(base: Option<&Value>, local: &mut Value, target: Option<&Value>) -> bool {
    if base == Some(local) {
        if let Some(target) = target {
            *local = target.clone();
            return true;
        }
        return false;
    }
    if let Value::Object(current) = local {
        if base.is_none_or(Value::is_object) && target.is_none_or(Value::is_object) {
            current.retain(|key, value| {
                merge_json(
                    base.and_then(|map| map.get(key)),
                    value,
                    target.and_then(|map| map.get(key)),
                )
            });
            if let Some(Value::Object(new)) = target {
                for (key, value) in new {
                    if !current.contains_key(key) && base.and_then(|map| map.get(key)).is_none() {
                        current.insert(key.clone(), value.clone());
                    }
                }
            }
        }
    }
    true
}

pub(super) struct Pending {
    pub path: String,
    pub previous: PackFile,
    pub format: Format,
}

impl Packs {
    async fn previous_defaults(
        &self,
        old: &Manifest,
        next: &Manifest,
        path: &str,
        previous: &PackFile,
        job: &Job,
    ) -> Result<Option<Vec<u8>>> {
        source::oid(&previous.sha)?;
        let mut base = self.download(old, path, previous)?;
        let history = self
            .catalogs
            .lock()
            .unwrap()
            .get(&next.tag.sha)
            .and_then(|catalog| {
                catalog.history.iter().find_map(|link| {
                    let entry = link.changes.get(path)?.before.as_ref()?;
                    let tag = link.base.as_ref()?;
                    (entry.sha == previous.sha).then(|| (tag.sha.clone(), entry.sha256.clone()))
                })
            });
        if !Downloader::valid(&base).await? {
            if let Some((commit, _)) = &history {
                base.url = self.repository.raw_url(commit, path)?.into();
            } else if old.tag == next.tag {
                return Ok(None);
            }
            if let Err(error) = self.net.get(&base, job).await {
                job.check()?;
                job.detail(
                    "pack-files",
                    format!("Could not recover prior defaults for {path}: {error}"),
                );
                return Ok(None);
            }
        }
        if let Some((_, sha256)) = history {
            if !Checksum::Sha256(sha256).verify(&base.target)? {
                return Ok(None);
            }
        }
        Ok(Some(fs::read(base.target)?))
    }

    pub(super) async fn merge_settings(
        &self,
        root: &Path,
        old: &Manifest,
        next: &mut Manifest,
        pending: Vec<Pending>,
        backup: &Path,
        job: &Job,
    ) -> Result<Overrides> {
        let mut overrides = Overrides::new();
        for Pending {
            path,
            previous,
            format,
        } in pending
        {
            job.check()?;
            let base = self
                .previous_defaults(old, next, &path, &previous, job)
                .await?;
            let local = fs::read(storage::safe_join(root, &path)?)?;
            let merged = if let Some(base) = base {
                let target = fs::read(self.blob_path(&next.files[&path]))?;
                format.merge(&base, &local, &target)
            } else {
                None
            };
            match merged {
                Some(bytes) if bytes != local => {
                    storage::atomic_write(&storage::safe_join(backup, &path)?, &local)?;
                    overrides.insert(path, bytes);
                }
                Some(_) => {}
                None => {
                    job.detail(
                        "pack-files",
                        format!("Keeping local {path}: no safe settings merge"),
                    );
                    next.files.insert(path, previous);
                }
            }
        }
        Ok(overrides)
    }
}

pub(super) fn preserve_config(
    root: &Path,
    changes: &[FileChange],
    overrides: &mut Overrides,
) -> Result<()> {
    for path in [JEI, EMBEDDIUM, OCULUS] {
        if !overrides.contains_key(path) && !changes.iter().any(|(name, _)| name == path) {
            let local = storage::safe_join(root, path)?;
            if local.is_file() {
                overrides.insert(path.to_owned(), fs::read(local)?);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ini_keys_stay_in_their_sections_and_local_deletions_survive() {
        let base = b"[a]\nKey = 1\n[b]\nKey = 1\nRemoved = true\n";
        let local = b"# Note\r\n[a]\r\nKey = 4\r\n[b]\r\nKey = 1\r\n";
        let target = b"[a]\nKey = 2\nNew = 1\n[b]\nKey = 3\nRemoved = false\n[c]\nKey = 5\n";
        let merged = Format::Ini.merge(base, local, target).unwrap();
        assert_eq!(
            merged,
            b"# Note\r\n[a]\r\nKey = 4\r\nNew = 1\r\n[b]\r\nKey = 3\r\n[c]\r\nKey = 5\r\n"
        );
        assert_eq!(Format::Ini.merge(target, &merged, target).unwrap(), merged);
    }

    #[test]
    fn nested_json_preserves_edits_and_removes_only_unchanged_defaults() {
        let base =
            br#"{"quality":{"old":1,"fog":true},"gone":{"x":1,"y":2},"list":[1],"deleted":1}"#;
        let local =
            br#"{"quality":{"old":1,"fog":false},"gone":{"x":1,"y":3},"list":[2],"custom":1}"#;
        let target = br#"{"quality":{"fog":true,"new":null},"list":[3],"deleted":2}"#;
        let result = Format::Json.merge(base, local, target).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&result).unwrap(),
            json!({
                "quality":{"fog":false,"new":null},"gone":{"y":3},"list":[2],"custom":1
            })
        );
        assert_eq!(Format::Json.merge(target, &result, target).unwrap(), result);
    }

    #[test]
    fn ambiguous_or_malformed_settings_are_not_rewritten() {
        for text in [
            b"FOG=1\nFOG=2".as_slice(),
            b"FOG=1\\\ncontinued",
            b"not a preset",
            b"\xff",
        ] {
            assert!(Format::Shader.merge(b"FOG=1", text, b"FOG=2").is_none());
        }
        assert!(Format::Json.merge(b"{}", b"{", b"{}").is_none());
    }
}
