#[cfg(feature = "bench-cli")]
pub mod cli;
pub mod experiment;
mod inputs;
mod process;
pub mod recipe;
mod recovery;
mod results;
pub mod snapshot;
mod stage;

use crate::{
    auth::{Auth, Credentials},
    jobs::Job,
    launch_options,
    runtime::{Runtime, Versions},
    storage::{self, Settings},
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, time::Duration};

#[derive(Clone, Copy)]
pub enum Account {
    Launcher,
    #[cfg(feature = "qa")]
    Fixture,
}

impl Account {
    async fn session(self, auth: &Auth, settings: &Settings, job: &Job) -> Result<Credentials> {
        match self {
            Self::Launcher => auth.session(&settings.microsoft_client_id, job).await,
            #[cfg(feature = "qa")]
            Self::Fixture => Ok(Credentials {
                minecraft_token: "qa-only-dummy-token".into(),
                profile: Some(crate::auth::Profile {
                    name: "AuramQA".into(),
                    uuid: "c7dad607797a4dd7b7f41d6d187aa2bc".into(),
                    xuid: "0".into(),
                }),
                ..Credentials::default()
            }),
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Terrain {
    pub dimension: String,
    pub radius: u16,
}

#[derive(Clone)]
pub struct Run {
    pub pack: PathBuf,
    pub assets: PathBuf,
    pub output: PathBuf,
    pub duration: Duration,
    pub warmup: Duration,
    pub hidden: bool,
    pub headless: bool,
    pub takes: Vec<recipe::Take>,
    pub accept_eula: bool,
    pub account: Account,
    pub author: Option<String>,
    pub terrain: Option<Terrain>,
    pub snapshot: Option<PathBuf>,
    pub variant: experiment::Variant,
    pub selections: Vec<String>,
    pub replay: Option<experiment::Identity>,
}

impl Run {
    pub fn seed(&self) -> i64 {
        self.takes.first().map_or(104729, |take| take.scene.seed)
    }
}

pub struct Runner {
    pub runtime: Runtime,
    pub auth: Auth,
    pub settings: Settings,
}

impl Runner {
    pub async fn run(&self, mut run: Run, job: &Job) -> Result<Value> {
        ensure!(
            run.accept_eula,
            "Accept the Minecraft EULA to run a local benchmark server"
        );
        fs::create_dir(&run.output).context("Create a new, unused benchmark output directory")?;
        run.output = run.output.canonicalize()?;
        let lease = fs::File::create_new(run.output.join("run.lock"))?;
        lease.try_lock()?;
        let summary = run.output.join("summary.json");
        storage::write_json(&summary, &json!({"schema":1,"status":"incomplete"}))?;
        let result = self.execute(&run, job).await;
        match &result {
            Ok(value) => storage::write_json(&summary, value)?,
            Err(error) => storage::write_json(
                &summary,
                &json!({"schema":1,"status":if job.cancel.is_cancelled(){"cancelled"}else{"incomplete"},"error":format!("{error:#}")}),
            )?,
        }
        result
    }

    async fn execute(&self, run: &Run, job: &Job) -> Result<Value> {
        let total = launch_options::automatic_memory()
            .system_memory_mib
            .unwrap_or(16384);
        let budget = total.saturating_mul(2) / 3;
        let server = if run.terrain.is_some() {
            (total / 2).clamp(3072, 32768)
        } else {
            (budget * 2 / 5).clamp(2048, 8192)
        };
        let client = if run.headless {
            0
        } else {
            budget.saturating_sub(server).clamp(3072, 12288)
        };
        let online = matches!(run.account, Account::Launcher);
        if run.terrain.is_none() && run.author.is_none() {
            recipe::validate(&run.takes, run.headless)?;
            ensure!(
                run.snapshot.is_none() || run.takes[0].scene.fixture != recipe::Fixture::Frontier,
                "Run frontier travel without a snapshot"
            );
            experiment::save(run, None)?;
        }
        if let Some(id) = &run.author {
            ensure!(recipe::identifier(id), "Invalid scene name");
            fs::create_dir_all(run.output.join("recipes/scenes"))?;
            fs::create_dir_all(run.output.join("recipes/suites"))?;
        }
        for index in 0..run.takes.len() {
            fs::create_dir(run.output.join(format!("take-{}", index + 1)))?;
        }
        let plan = json!({"schema":2,"owner":std::process::id(),"durationMs":run.duration.as_millis(),"warmupMs":run.warmup.as_millis(),"clientMiB":client,"serverMiB":server,"systemMiB":total,"hidden":run.hidden,"fixture":!online,"terrain":run.terrain,"takes":run.takes,"headless":run.headless,"seed":run.seed(),"author":run.author});
        storage::write_json(&run.output.join("plan.json"), &plan)?;
        let ready = self.runtime.ensure(Versions::read(&run.pack)?, job).await?;
        let session = if !run.headless {
            Some(run.account.session(&self.auth, &self.settings, job).await?)
        } else {
            None
        };
        let temp = tempfile::Builder::new()
            .prefix("bench-")
            .tempdir_in(&self.runtime.layout.root)?;
        let root = temp.path().canonicalize()?;
        recovery::register(&run.output, &root)?;
        job.progress("bench", "Preparing isolated copies", 0, 0);
        let staging = (run.clone(), root.clone(), job.clone());
        let versions = ready.versions.clone();
        tokio::task::spawn_blocking(move || {
            let (run, root, job) = staging;
            stage::stage(&run, &root, &job)?;
            experiment::apply(&run, &root, &job)?;
            inputs::record(&run, &root, &versions, &job)
        })
        .await??;
        let trial = process::Trial {
            runner: self,
            run,
            ready: &ready,
            root: &root,
            job,
        };
        let mut children = process::Children::default();
        let result = tokio::select! {
            _ = job.cancel.cancelled() => Err(anyhow::anyhow!("Cancelled")),
            result = tokio::time::timeout(run.duration + run.warmup + Duration::from_secs(900 + run.takes.len() as u64*900), trial.start(&mut children, session.as_ref(), client, server, online)) => result.with_context(|| process::timeout_reason(&run.output)).and_then(|result|result),
        };
        if result.is_err() {
            let _ = storage::write_json(&run.output.join("cancel.json"), &true);
        }
        let finished = children.finish().await;
        if let Err(error) = finished {
            let saved = temp.keep();
            return Err(error.context(format!(
                "Retained scratch at {} for recovery",
                saved.display()
            )));
        }
        temp.close().context("Remove benchmark scratch directory")?;
        result?;
        let evidence = |name: &str| -> Result<Value> {
            storage::read_json(&run.output.join(format!("{name}.json")))
        };
        if let Some(id) = &run.author {
            let recipes = run.output.join("recipes");
            recipe::Catalog::read(&recipes)?.resolve(std::slice::from_ref(id), false)?;
            fs::File::open(run.output.join("world/level.dat"))
                .context("Authoring server did not save")?;
            return Ok(
                json!({"schema":1,"status":"complete","completion":evidence("server-done")?,"recipes":recipes,"world":run.output.join("world")}),
            );
        }
        if let Some(terrain) = &run.terrain {
            ensure!(
                run.output.join("world/level.dat").is_file(),
                "Server did not save a world"
            );
            let completion = evidence("server-done")?;
            let radius = i32::from(terrain.radius);
            let expected: usize = (-radius..=radius)
                .map(|column| {
                    (-radius..=radius)
                        .filter(|row| column * column + row * row <= radius * radius)
                        .count()
                })
                .sum();
            ensure!(
                completion["verifiedChunks"] == expected && completion["terrain"] == json!(terrain),
                "Terrain verification incomplete; resume from the stopped snapshot"
            );
            return Ok(
                json!({"schema":1,"status":"complete","world":run.output.join("world"),"completion":completion,"plan":plan}),
            );
        }
        let mut scenes = Vec::new();
        for (index, take) in run.takes.iter().enumerate() {
            let folder = format!("take-{}", index + 1);
            let root = run.output.join(&folder);
            let result = results::summarize(&root, take, run.headless)
                .with_context(|| format!("{folder} {}", take.scene.id))?;
            storage::write_json(&root.join("summary.json"), &result)?;
            scenes.push(result);
        }
        Ok(
            json!({"schema":2,"status":"complete","scenes":scenes,"headless":run.headless,"hidden":run.hidden,"fixture":!online,"output":run.output}),
        )
    }
}
