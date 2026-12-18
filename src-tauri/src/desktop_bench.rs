use crate::{
    bench::{self, Account, Run, Runner},
    desktop::{Backend, Core},
    jobs::PhaseSpec,
    storage,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tauri::Emitter;
use tauri_plugin_opener::OpenerExt;

const TITLE: &str = "Auram benchmark";

pub fn active(core: &Core) -> bool {
    core.jobs.busy()
        && core
            .jobs
            .progress()
            .is_some_and(|progress| progress.title == TITLE)
}

#[cfg(feature = "qa")]
pub fn fixture() -> bool {
    std::env::var_os("AURAM_QA_DATA_DIR").is_some()
        && std::env::var("AURAM_BENCH_QA").as_deref() == Ok("1")
}

fn directory(core: &Core) -> Result<PathBuf> {
    let root = storage::safe_join(&core.layout.root, "benchmarks")?;
    fs::create_dir_all(&root)?;
    Ok(root)
}

#[cfg(feature = "qa")]
pub fn qa_driver(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    use tauri::Listener;
    if !fixture() || std::env::var("AURAM_QA_BENCH_EULA").as_deref() != Ok("true") {
        return builder;
    }
    builder
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
            let root = storage::Layout::discover()?.root;
            let handle = app.handle().clone();
            app.listen("bench-qa", move |event| {
                crate::qa_event(&root, "benchmark_ui", "observed", event.payload());
                if event.payload().contains("exported:") {
                    handle.exit(0);
                }
                if event.payload().contains("failed:") {
                    handle.exit(1);
                }
            });
            Ok(())
        })
        .on_page_load(|webview, load| {
            if load.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = webview.eval(include_str!("../../scripts/benchmark-native-qa.js"));
            }
        })
}

fn valid(id: &str) -> bool {
    id.len() == 36 && id.starts_with("run-") && id[4..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn result(root: &Path, id: &str) -> Result<Value> {
    ensure!(valid(id), "Invalid benchmark ID");
    let folder = storage::safe_join(root, id)?;
    let summary: Value = storage::read_json(&storage::safe_join(&folder, "summary.json")?)?;
    ensure!(summary["status"] == "complete", "Run incomplete");
    let inputs: Value = storage::read_json(&storage::safe_join(&folder, "inputs.json")?)?;
    let scenes = summary["scenes"].as_array().context("Missing scenes")?;
    let rows: Vec<_> = scenes.iter().map(|scene| json!({"title":scene["title"],"native":scene["frames"]["rate"],"p99":scene["frames"]["durationMs"]["p99"],"presented":scene["flow"]["presentedFps"],"generated":scene["flow"]["generatedFps"],"real":scene["flow"]["realFps"],"tick":scene["ticks"]["durationMs"]["p95"],"tps":scene["ticks"]["rate"]})).collect();
    Ok(
        json!({"id":id,"pack":inputs["release"]["name"],"display":summary["scenes"][0]["display"],"width":summary["scenes"][0]["startup"]["width"],"height":summary["scenes"][0]["startup"]["height"],"hidden":summary["hidden"],"scenes":rows}),
    )
}

fn history(root: &Path) -> Result<Value> {
    let mut ids = fs::read_dir(root)?
        .filter_map(|item| item.ok()?.file_name().into_string().ok())
        .filter(|id| valid(id))
        .collect::<Vec<_>>();
    ids.sort_unstable();
    let mut latest = None;
    let mut previous = None;
    for id in ids.iter().rev().take(50) {
        let Ok(data) = result(root, id) else {
            continue;
        };
        let Some(ref current) = latest else {
            latest = Some(data);
            continue;
        };
        let current: &Value = current;
        let first = storage::safe_join(root, current["id"].as_str().context("Invalid run")?)?;
        let other = storage::safe_join(root, id)?;
        if bench::compare::compare(&other, &first, 1, 1, None, None)
            .is_ok_and(|comparison| comparison["matched"] == true)
        {
            previous = Some(data);
            break;
        }
    }
    Ok(json!({"latest":latest,"previous":previous}))
}

#[tauri::command]
pub async fn benchmark_history(backend: tauri::State<'_, Backend>) -> Result<Value, String> {
    let core = backend.core()?;
    tokio::task::spawn_blocking(move || history(&directory(&core)?))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("{error:#}"))
}

async fn consumer(core: &Core, job: &crate::jobs::Job, agree: bool) -> Result<Value> {
    ensure!(agree, "Accept the Minecraft EULA to run a local benchmark");
    ensure!(
        !core.game.status().running,
        "Close the running game to benchmark without a second client"
    );
    let (account, hidden) = (Account::Launcher, false);
    #[cfg(feature = "qa")]
    let (account, hidden) = if fixture() {
        (Account::Fixture, true)
    } else {
        (account, hidden)
    };
    let runner = Runner {
        runtime: core.runtime.clone(),
        auth: core.auth.clone(),
        settings: core.settings(),
    };
    let selections = vec!["consumer".into()];
    let takes = bench::provision::catalog(None, None)?.resolve(&selections, false)?;
    let duration = Duration::from_millis(takes.iter().map(|take| take.duration_ms).sum());
    let source = runner.provision(job).await?;
    let root = directory(core)?;
    let id = format!(
        "run-{:016x}{:016x}",
        chrono::Utc::now().timestamp_millis(),
        rand::random::<u64>()
    );
    let run = Run {
        pack: source.path().into(),
        assets: source.path().join("tools/aurambench/build/libs"),
        output: root.join(&id),
        duration,
        warmup: Duration::from_secs(60),
        hidden,
        headless: false,
        account,
        accept_eula: agree,
        takes,
        selections,
        diagnostics: Default::default(),
        variant: Default::default(),
        author: None,
        terrain: None,
        snapshot: None,
        replay: None,
    };
    runner.run(run, job).await?;
    history(&root)
}

#[tauri::command]
pub async fn run_benchmark(
    backend: tauri::State<'_, Backend>,
    app: tauri::AppHandle,
    agree: bool,
) -> Result<Value, String> {
    let core = backend.core()?;
    let lease = core
        .jobs
        .begin(
            TITLE,
            &[PhaseSpec("bench-pack", "Prepare pack", false)],
            Arc::new(move |progress| {
                let _ = app.emit("progress", progress);
            }),
        )
        .map_err(|error| error.to_string())?;
    let result = consumer(&core, &lease.job, agree).await.map_err(|error| {
        if lease.job.cancel.is_cancelled() {
            "Benchmark cancelled".into()
        } else {
            format!("{error:#}")
        }
    });
    lease.job.finish(result.as_ref().err().cloned());
    result
}

#[tauri::command]
pub fn benchmark_files(
    backend: tauri::State<'_, Backend>,
    app: tauri::AppHandle,
    id: String,
    export: bool,
) -> Result<String, String> {
    let core = backend.core()?;
    let handle = || -> Result<String> {
        ensure!(valid(&id), "Invalid run");
        let folder = storage::safe_join(&directory(&core)?, &id)?;
        if export {
            let name = format!(
                "Auram-QA-{}.zip",
                chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f")
            );
            bench::export::export(&folder, &folder.join(&name))?;
            Ok(name)
        } else {
            app.opener()
                .open_path(folder.display().to_string(), None::<&str>)?;
            Ok(String::new())
        }
    };
    handle().map_err(|error| format!("{error:#}"))
}
