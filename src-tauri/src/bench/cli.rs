use super::{
    experiment::{Manifest, Setting, Variant},
    Account, Run, Runner,
};
use crate::{
    auth::Auth,
    download::Downloader,
    jobs::Job,
    runtime::{Platform, Runtime},
    storage::{self, Layout},
};
use anyhow::{ensure, Result};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::{path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

#[derive(Parser)]
#[command(name = "auram")]
enum Cli {
    Bench {
        #[command(subcommand)]
        command: Action,
        #[arg(long, global = true)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum Action {
    Provision {
        #[arg(long)]
        data: Option<PathBuf>,
    },
    Analyze {
        run: PathBuf,
    },
    Export {
        run: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    Compare {
        baseline: PathBuf,
        candidate: PathBuf,
        #[arg(long, default_value_t = 1)]
        baseline_condition: usize,
        #[arg(long, default_value_t = 1)]
        candidate_condition: usize,
        #[arg(long)]
        max_frame_ms_regression: Option<f64>,
        #[arg(long)]
        max_tick_ms_regression: Option<f64>,
    },
    Author {
        id: String,
        #[command(flatten)]
        common: Common,
    },
    Package {
        snapshot: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        compare_gzip: bool,
    },
    Import {
        archive: PathBuf,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        output: PathBuf,
    },
    Fetch {
        url: String,
        #[arg(long)]
        bytes: u64,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        data: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
    },
    List {
        #[arg(long)]
        pack: Option<PathBuf>,
        #[arg(long)]
        recipes: Option<PathBuf>,
    },
    Status {
        output: PathBuf,
    },
    Recover {
        output: PathBuf,
        #[arg(long)]
        data: Option<PathBuf>,
    },
    Run {
        #[arg(required = true)]
        scenes: Vec<String>,
        #[arg(long)]
        recipes: Option<PathBuf>,
        #[arg(long)]
        headless: bool,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        hidden: bool,
        #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u64).range(0..=3600))]
        warmup: u64,
        #[command(flatten)]
        variations: Variations,
    },
    Replay {
        manifest: PathBuf,
        #[arg(long)]
        only: Option<usize>,
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        variations: Variations,
    },
    Prepare {
        #[command(flatten)]
        common: Common,
        #[arg(long,default_value_t=128,value_parser=clap::value_parser!(u16).range(1..=256))]
        radius: u16,
        #[arg(long, default_value = "minecraft:overworld")]
        dimension: String,
    },
}

#[derive(clap::Args)]
struct Variations {
    #[arg(long, value_enum)]
    profile: Option<super::Profile>,
    #[arg(long)]
    screenshots: bool,
    #[arg(long)]
    jfr: bool,
    #[arg(long, default_value_t=1, value_parser=clap::value_parser!(u16).range(1..=32))]
    repeat: u16,
    #[arg(long, value_enum, value_delimiter = ',')]
    settings: Vec<Setting>,
    #[arg(long)]
    candidate: Option<PathBuf>,
}

#[derive(clap::Args)]
struct Common {
    #[arg(long)]
    pack: Option<PathBuf>,
    #[arg(long)]
    data: Option<PathBuf>,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    accept_eula: bool,
    #[arg(long)]
    snapshot: Option<PathBuf>,
}

pub async fn main(account: Account) -> ExitCode {
    let Cli::Bench {
        command,
        json: machine,
    } = Cli::parse();
    let job = Job::new(
        "Benchmark",
        &[],
        Arc::new(move |progress| {
            if progress.operation == "bench" {
                if machine {
                    eprintln!(
                        "{}",
                        json!({"schema":1,"event":"progress","stage":progress.message,"phase":progress.phases.get(progress.active_phase)})
                    );
                } else {
                    eprintln!("{}", progress.message);
                }
            }
        }),
    );
    let stop = job.cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop.cancel();
        }
    });
    match execute(command, account, &job).await {
        Ok(value) => {
            if machine {
                println!("{value}");
            } else {
                println!("{value:#}");
            }
            match value["status"].as_str() {
                Some("regression") => ExitCode::from(4),
                Some("incomplete" | "inconclusive") => ExitCode::from(3),
                Some("cancelled") => ExitCode::from(130),
                _ => ExitCode::SUCCESS,
            }
        }
        Err(error) => {
            let cancelled = job.cancel.is_cancelled();
            println!(
                "{}",
                json!({"schema":1,"status":if cancelled {"cancelled"} else {"incomplete"},"error":format!("{error:#}")})
            );
            ExitCode::from(if cancelled { 130 } else { 3 })
        }
    }
}

fn runner(data: Option<PathBuf>) -> Result<Runner> {
    let layout = match data {
        Some(root) => Layout::new(root)?,
        None => Layout::discover()?,
    };
    let net = Downloader::new(&layout)?;
    let settings = storage::read_optional(&layout.state("settings.json"))?.unwrap_or_default();
    Ok(Runner {
        auth: Auth::new(net.client.clone()),
        settings,
        runtime: Runtime {
            layout,
            net,
            platform: Platform::current()?,
        },
    })
}

async fn execute(command: Action, account: Account, job: &Job) -> Result<Value> {
    let mut selections = Vec::new();
    let mut variants = Variations {
        profile: None,
        screenshots: false,
        jfr: false,
        repeat: 1,
        settings: Vec::new(),
        candidate: None,
    };
    let mut replay = None;
    let mut author = None;
    let (common, hidden, seconds, warmup, terrain, takes, headless) = match command {
        Action::Provision { data } => {
            let runner = runner(data)?;
            let source = runner.provision(job).await?;
            let release: Value = storage::read_json(&source.path().join("release.json"))?;
            return Ok(json!({"schema":1,"status":"complete","release":release}));
        }
        Action::Analyze { run } => return super::report::analyze(&run),
        Action::Export { run, output } => return super::export::export(&run, &output),
        Action::Compare {
            baseline,
            candidate,
            baseline_condition,
            candidate_condition,
            max_frame_ms_regression,
            max_tick_ms_regression,
        } => {
            return super::compare::compare(
                &baseline,
                &candidate,
                baseline_condition,
                candidate_condition,
                max_frame_ms_regression,
                max_tick_ms_regression,
            )
        }
        Action::Author { id, common } => {
            ensure!(super::recipe::identifier(&id), "Use a lowercase scene ID");
            author = Some(id);
            (common, false, 86400, 0, None, Vec::new(), false)
        }
        Action::Package {
            snapshot,
            output,
            compare_gzip,
        } => return super::snapshot::package(&snapshot, &output, compare_gzip, job),
        Action::Import {
            archive,
            sha256,
            output,
        } => return super::snapshot::import(&archive, &sha256, &output, job),
        Action::Fetch {
            url,
            bytes,
            sha256,
            data,
            output,
        } => {
            let layout = data.map(Layout::new).unwrap_or_else(Layout::discover)?;
            let archive = super::snapshot::fetch(&layout, &url, bytes, &sha256, job).await?;
            return super::snapshot::import(&archive, &sha256, &output, job);
        }
        Action::List { pack, recipes } => {
            let catalog = super::provision::catalog(pack.as_deref(), recipes)?;
            return Ok(json!({"schema":2,"scenes":catalog.scenes,"suites":catalog.suites}));
        }
        Action::Status { output } => return super::recovery::status(&output),
        Action::Recover { output, data } => {
            let layout = match data {
                Some(root) => Layout::new(root)?,
                None => Layout::discover()?,
            };
            return super::recovery::recover(&output, &layout.root);
        }
        Action::Run {
            common,
            hidden,
            scenes,
            recipes,
            headless,
            warmup,
            variations,
        } => {
            let catalog = super::provision::catalog(common.pack.as_deref(), recipes)?;
            let takes = catalog.resolve(&scenes, headless)?;
            selections = scenes;
            variants = variations;
            let seconds = takes.iter().map(|take| take.duration_ms / 1000).sum();
            (common, hidden, seconds, warmup, None, takes, headless)
        }
        Action::Replay {
            manifest,
            only,
            common,
            mut variations,
        } => {
            let recorded = Manifest::read(&manifest, only)?;
            if variations.profile.is_none() {
                variations.profile = Some(recorded.diagnostics.profile);
                variations.screenshots |= recorded.diagnostics.screenshots;
                variations.jfr |= recorded.diagnostics.jfr;
            }
            if variations.settings.is_empty() {
                variations.settings.push(recorded.settings);
            }
            ensure!(
                recorded.candidate.is_empty() || variations.candidate.is_some(),
                "Supply --candidate for this local build"
            );
            selections = recorded.selections;
            replay = recorded.identity;
            variants = variations;
            let seconds = recorded
                .takes
                .iter()
                .map(|take| take.duration_ms / 1000)
                .sum();
            (
                common,
                recorded.hidden,
                seconds,
                recorded.warmup,
                None,
                recorded.takes,
                recorded.headless,
            )
        }
        Action::Prepare {
            common,
            radius,
            dimension,
        } => (
            common,
            true,
            172800,
            0,
            Some(super::Terrain { dimension, radius }),
            Vec::new(),
            true,
        ),
    };
    let Common {
        pack,
        data,
        output,
        accept_eula,
        snapshot,
    } = common;
    #[cfg(feature = "qa")]
    if matches!(account, Account::Fixture) {
        ensure!(
            (hidden || headless) && data.is_some(),
            "Fixture requires --hidden and a private --data directory"
        );
    }
    ensure!(
        accept_eula,
        "Pass --accept-eula to accept the Minecraft EULA for this server"
    );
    let runner = runner(data)?;
    let source;
    let pack = match pack {
        Some(root) => root.canonicalize()?,
        None => {
            source = runner.provision(job).await?;
            source.path().canonicalize()?
        }
    };
    ensure!(
        !headless || (!variants.screenshots && variants.profile != Some(super::Profile::Client)),
        "Client evidence requires a rendering run"
    );
    let run = Run {
        diagnostics: super::Diagnostics {
            profile: variants.profile.unwrap_or_default(),
            screenshots: variants.screenshots,
            jfr: variants.jfr,
        },
        assets: pack.join("tools/aurambench/build/libs"),
        pack,
        output,
        hidden,
        takes,
        headless,
        accept_eula,
        duration: Duration::from_secs(seconds),
        warmup: Duration::from_secs(warmup),
        account,
        author,
        terrain,
        snapshot,
        variant: Variant {
            settings: Setting::Pack,
            candidate: variants.candidate,
        },
        selections,
        replay,
    };
    if variants.settings.is_empty() {
        variants.settings.push(Setting::Pack);
    }
    runner
        .series(run, variants.settings, variants.repeat, job)
        .await
}
