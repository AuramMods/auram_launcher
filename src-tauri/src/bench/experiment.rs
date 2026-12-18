use super::{inputs, recipe, Run, Runner};
use crate::{jobs::Job, storage};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "bench-cli", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum Setting {
    #[default]
    Pack,
    FlowOff,
    FlowOn,
}

#[derive(Clone, Default)]
pub struct Variant {
    pub settings: Setting,
    pub candidate: Option<PathBuf>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub build: String,
    pub world: Option<String>,
    #[serde(default)]
    pub settings: Setting,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    #[serde(default)]
    pub diagnostics: super::Diagnostics,
    pub schema: u32,
    pub selections: Vec<String>,
    pub takes: Vec<recipe::Take>,
    pub hidden: bool,
    pub headless: bool,
    pub warmup: u64,
    pub settings: Setting,
    pub identity: Option<Identity>,
    pub candidate: BTreeMap<String, String>,
}

impl Manifest {
    pub fn read(path: &Path, only: Option<usize>) -> Result<Self> {
        ensure!(
            fs::metadata(path)?.len() <= 64 * 1024 * 1024,
            "Manifest too large"
        );
        let mut manifest: Self = storage::read_json(path)?;
        ensure!(
            manifest.schema == 1 && manifest.warmup <= 3600,
            "Unsupported manifest or warm-up"
        );
        if let Some(index) = only {
            let take = manifest
                .takes
                .get(index.checked_sub(1).context("Take numbers start at 1")?)
                .context("No such take")?
                .clone();
            manifest.selections = vec![take.scene.id.clone()];
            manifest.takes = vec![take];
        }
        recipe::validate(&manifest.takes, manifest.headless)?;
        Ok(manifest)
    }
}

pub(super) fn save(run: &Run, identity: Option<Identity>) -> Result<()> {
    let candidate = storage::read_optional(&run.output.join("candidate.json"))?.unwrap_or_default();
    let manifest = Manifest {
        diagnostics: run.diagnostics,
        schema: 1,
        takes: run.takes.clone(),
        selections: run.selections.clone(),
        hidden: run.hidden,
        headless: run.headless,
        warmup: run.warmup.as_secs(),
        settings: run.variant.settings,
        identity,
        candidate,
    };
    storage::write_json(&run.output.join("manifest.json"), &manifest)?;
    if let (Some(previous), Some(actual)) = (&run.replay, &manifest.identity) {
        ensure!(
            previous.world == actual.world,
            "Replay world differs: supply the original --snapshot"
        );
        if run.variant.candidate.is_none() && run.variant.settings == previous.settings {
            ensure!(
                previous.build == actual.build,
                "Replay inputs differ: explicitly select a candidate or settings change"
            );
        }
    }
    Ok(())
}

pub(super) fn apply(run: &Run, root: &Path, job: &Job) -> Result<()> {
    if let Some(directory) = &run.variant.candidate {
        let files = inputs::inventory(directory, job)?;
        ensure!(!files.is_empty(), "Empty candidate directory");
        for name in files.keys() {
            let source = storage::safe_join(directory, name)?;
            let (folder, file) = name
                .split_once('/')
                .context("Use mods/, config/ or shaderpacks/ in the candidate")?;
            ensure!(
                match folder {
                    "mods" =>
                        file.ends_with(".jar")
                            && !file.contains('/')
                            && !file.eq_ignore_ascii_case("AuramBench.jar"),
                    "config" | "shaderpacks" => true,
                    _ => false,
                },
                "Unexpected candidate: {name}"
            );
            let mut installed = false;
            for side in ["client", "server"] {
                let target = storage::safe_join(&root.join(side), name)?;
                if target.is_file() {
                    fs::copy(&source, &target)?;
                    ensure!(
                        crate::runtime::file_sha256(&target)? == files[name],
                        "Candidate changed during copy"
                    );
                    installed = true;
                }
            }
            ensure!(
                installed,
                "No matching staged file for {name}; use the installed file name"
            );
        }
        storage::write_json(&run.output.join("candidate.json"), &files)?;
    }
    if run.variant.settings != Setting::Pack {
        ensure!(!run.headless, "Flow settings require a client");
        let path = root.join("client/config/auramflow.json");
        let mut options: Value = storage::read_json(&path)?;
        let fields = options.as_object_mut().context("Malformed Flow settings")?;
        fields.insert(
            "enabled".into(),
            json!(run.variant.settings == Setting::FlowOn),
        );
        fields.insert("nativeOnly".into(), json!(false));
        storage::write_json(&path, &options)?;
    }
    Ok(())
}

impl Runner {
    pub async fn series(
        &self,
        mut run: Run,
        settings: Vec<Setting>,
        repeat: u16,
        job: &Job,
    ) -> Result<Value> {
        ensure!(
            (1..=32).contains(&repeat) && (1..=3).contains(&settings.len()),
            "Expected 1–32 repetitions and 1–3 settings"
        );
        if repeat == 1 && settings.len() == 1 {
            run.variant.settings = settings[0];
            return self.run(run, job).await;
        }
        let root = run.output.clone();
        fs::create_dir(&root).context("Use a new series output directory")?;
        let lock = fs::File::create_new(root.join("run.lock"))?;
        lock.try_lock()?;
        let path = root.join("summary.json");
        let mut summary =
            json!({"schema":2,"status":"incomplete","settings":settings,"repeat":repeat,"runs":[]});
        for number in 1..=repeat {
            for index in 0..settings.len() {
                let variant = if number % 2 == 0 {
                    settings.len() - 1 - index
                } else {
                    index
                };
                let name = format!("condition-{}-r{number}", variant + 1);
                run.output = root.join(&name);
                run.variant.settings = settings[variant];
                summary["current"] = json!(name);
                storage::write_json(&path, &summary)?;
                job.progress("bench", &name, 0, 0);
                job.check()?;
                if let Err(error) = self.run(run.clone(), job).await {
                    summary["error"] = json!(format!("{error:#}"));
                    if job.cancel.is_cancelled() {
                        summary["status"] = json!("cancelled");
                    }
                    storage::write_json(&path, &summary)?;
                    return Err(error.context(name));
                }
                summary["runs"]
                    .as_array_mut()
                    .context("Invalid series")?
                    .push(json!({"directory":name,"condition":variant+1,"repeat":number}));
            }
        }
        summary["status"] = json!("complete");
        summary["current"] = Value::Null;
        storage::write_json(&path, &summary)?;
        Ok(summary)
    }
}
