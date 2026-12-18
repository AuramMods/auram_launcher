use super::{Account, Run, Runner};
use crate::{
    auth::Auth,
    download::Downloader,
    jobs::Job,
    runtime::{Platform, Runtime},
    storage::{self, Layout},
};
use anyhow::{ensure, Context, Result};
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
    Status {
        output: PathBuf,
    },
    Recover {
        output: PathBuf,
        #[arg(long)]
        data: Option<PathBuf>,
    },
    Run {
        scene: String,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        hidden: bool,
        #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u64).range(0..=3600))]
        warmup: u64,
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
struct Common {
    #[arg(long)]
    pack: PathBuf,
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
                        json!({"schema":1,"event":"progress","stage":progress.message})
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
            ExitCode::SUCCESS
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

async fn execute(command: Action, account: Account, job: &Job) -> Result<Value> {
    let (common, hidden, seconds, warmup, terrain) = match command {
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
            scene,
            warmup,
        } => {
            let seconds: u64 = scene
                .strip_prefix("overworld.flyby:")
                .and_then(|value| value.strip_suffix('s'))
                .context("Expected overworld.flyby:<seconds>s")?
                .parse()?;
            ensure!((1..=86400).contains(&seconds), "Invalid duration");
            (common, hidden, seconds, warmup, None)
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
            hidden && data.is_some(),
            "Fixture requires --hidden and a private --data directory"
        );
    }
    let layout = match data {
        Some(root) => Layout::new(root)?,
        None => Layout::discover()?,
    };
    let net = Downloader::new(&layout)?;
    let settings = storage::read_optional(&layout.state("settings.json"))?.unwrap_or_default();
    let runner = Runner {
        auth: Auth::new(net.client.clone()),
        settings,
        runtime: Runtime {
            layout,
            net,
            platform: Platform::current()?,
        },
    };
    let pack = pack.canonicalize()?;
    let run = Run {
        assets: pack.join("tools/aurambench/build/libs"),
        pack,
        output,
        hidden,
        accept_eula,
        duration: Duration::from_secs(seconds),
        warmup: Duration::from_secs(warmup),
        account,
        terrain,
        snapshot,
    };
    runner.run(run, job).await
}
