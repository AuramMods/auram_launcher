use super::{experiment::Manifest, results, Run};
use crate::storage::{atomic_write, read_json, safe_join};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn partial(run: &Run) -> Vec<Value> {
    run.takes
        .iter()
        .enumerate()
        .filter_map(|(index, take)| {
            let root = run.output.join(format!("take-{}", index + 1));
            if !root.join("server-done.json").is_file()
                || (!run.headless && !root.join("client-done.json").is_file())
            {
                return None;
            }
            let mut scene = results::summarize(&root, take, run.headless, run.diagnostics).ok()?;
            scene["take"] = json!(index + 1);
            Some(scene)
        })
        .collect()
}

pub fn analyze(root: &Path) -> Result<Value> {
    let lock = std::fs::File::open(safe_join(root, "run.lock")?)?;
    lock.try_lock_shared().context("This run is still active")?;
    let manifest = Manifest::read(&safe_join(root, "manifest.json")?, None)?;
    let mut saved: Value = read_json(&safe_join(root, "summary.json")?)?;
    let mut scenes = Vec::new();
    for (index, take) in manifest.takes.iter().enumerate() {
        let dir = safe_join(root, &format!("take-{}", index + 1))?;
        let mut scene = results::summarize(&dir, take, manifest.headless, manifest.diagnostics)
            .with_context(|| format!("take-{} {}", index + 1, take.scene.id))?;
        scene["take"] = json!(index + 1);
        scenes.push(scene);
    }
    saved["scenes"] = json!(scenes);
    saved["diagnostics"] = json!(manifest.diagnostics);
    saved["hidden"] = json!(manifest.hidden);
    saved["headless"] = json!(manifest.headless);
    crate::storage::write_json(&safe_join(root, "analysis.json")?, &saved)?;
    write(root, &saved)?;
    Ok(saved)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn number(field: &Value) -> String {
    field
        .as_f64()
        .map_or_else(|| "—".into(), |value| format!("{value:.2}"))
}

fn timeline(scene: &Value) -> String {
    let start = scene["window"]["startNs"].as_u64().unwrap_or_default();
    let offset =
        |event: &Value| event["timeNs"].as_u64().unwrap_or(0).saturating_sub(start) as f64 / 1e6;
    let mut items = Vec::new();
    for (key, label) in [("frames", "Frame"), ("ticks", "Tick")] {
        for spike in scene[key]["spikes"].as_array().into_iter().flatten() {
            if let Some(at) = spike["atMs"].as_f64() {
                items.push((at, format!("{label} · {} ms", number(&spike["ms"]))));
            }
        }
    }
    let gap = &scene["ticks"]["longestGap"];
    if let Some(at) = gap["atMs"].as_f64() {
        items.push((at, format!("No recorded tick · {} ms", number(&gap["ms"]))));
    }
    for event in scene["actions"].as_array().into_iter().flatten().take(250) {
        items.push((
            offset(event),
            format!(
                "{} · tick {}",
                escape(event["kind"].as_str().unwrap_or("Action")),
                event["tick"].as_u64().unwrap_or_default()
            ),
        ));
    }
    for shot in scene["captures"]["shots"].as_array().into_iter().flatten() {
        items.push((
            offset(shot),
            format!(
                "{} · frame {}",
                escape(shot["kind"].as_str().unwrap_or("Capture")),
                shot["frameId"].as_u64().unwrap_or_default()
            ),
        ));
    }
    items.sort_by(|left, right| left.0.total_cmp(&right.0));
    items
        .iter()
        .map(|(at, label)| format!("<li><time>+{:.3} s</time>{label}</li>", at / 1000.))
        .collect()
}

fn section(root: &Path, index: usize, scene: &Value) -> String {
    let dir = format!("take-{index}");
    let heading = escape(scene["title"].as_str().unwrap_or_default());
    let mut html =
        format!("<section><small>TAKE {index:02}</small><h2>{heading}</h2><div class=stats>");
    for (label, key) in [
        ("Native FPS", "/frames/rate"),
        ("Presented R + G", "/flow/presentedFps"),
        ("Real FPS", "/flow/realFps"),
        ("Generated FPS", "/flow/generatedFps"),
        ("Holds / s", "/flow/holdFps"),
        ("Frame p99 · ms", "/frames/durationMs/p99"),
        ("1% low · FPS", "/frames/durationMs/low1Fps"),
        ("Source p95 · ms", "/flow/sourceAgeMs/p95"),
        ("Ticks / s", "/ticks/rate"),
        ("Tick p99 · ms", "/ticks/durationMs/p99"),
        ("Ticks > 50 ms", "/ticks/durationMs/over50"),
        ("Max tick gap · ms", "/ticks/longestGap/ms"),
        ("Items / s", "/productsPerSecond"),
        ("Crossing · ms", "/transitionMs"),
    ] {
        if let Some(field) = scene.pointer(key) {
            html.push_str(&format!(
                "<div>{label}<strong>{}</strong></div>",
                number(field)
            ));
        }
    }
    html.push_str("</div>");
    for row in scene["flow"]["deadlines"].as_array().into_iter().flatten() {
        let fraction = row["fraction"].as_f64().unwrap_or_default().clamp(0., 1.);
        html.push_str(&format!(
            "<p>{} Hz <meter min=0 max=1 value='{fraction}'></meter> {:.1}% · {} missed slots</p>",
            row["hz"].as_u64().unwrap_or_default(),
            fraction * 100.,
            row["missed"].as_u64().unwrap_or_default()
        ));
    }
    for shot in scene["captures"]["shots"].as_array().into_iter().flatten() {
        if let Some(name) = shot["file"].as_str().filter(|name| {
            name.ends_with(".png")
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        }) {
            html.push_str(&format!(
                "<a href='{dir}/{name}'><img loading=lazy src='{dir}/{name}' alt='{name}'></a>"
            ));
        }
    }
    html.push_str(&format!("<details><summary>Slowest intervals, captures and first 250 actions</summary><ol>{}</ol></details>",timeline(scene)));
    for file in [
        "summary.json",
        "actions.json",
        "frames.csv",
        "flow.csv",
        "ticks.csv",
        "client-jvm.csv",
        "server-jvm.csv",
        "client-cpu.sparkprofile",
        "server-cpu.sparkprofile",
        "client-alloc.sparkprofile",
        "server-alloc.sparkprofile",
        "client-window.jfr",
        "server-window.jfr",
        "captures.json",
    ] {
        if root.join(&dir).join(file).is_file() {
            html.push_str(&format!("<a href='{dir}/{file}'>{file}</a> "));
        }
    }
    html.push_str("</section>");
    html
}

pub fn write(root: &Path, summary: &Value) -> Result<()> {
    let mode = if summary["headless"] == true {
        "Dedicated simulation"
    } else if summary["hidden"] == true {
        "Hidden rendering"
    } else {
        "Windowed session"
    };
    let profile = escape(
        summary["diagnostics"]["profile"]
            .as_str()
            .unwrap_or("unknown"),
    );
    let status = escape(summary["status"].as_str().unwrap_or("incomplete"));
    let mut html = include_str!("report.html").to_owned();
    html.push_str(&format!("<small>{mode} / {profile}</small><h1>AuramBench</h1><p>{status} · <a href='summary.json'>Summary</a> <a href='manifest.json'>Replay manifest</a> <a href='inputs.json'>Build &amp; settings</a></p>"));
    if let Some(error) = summary["error"].as_str() {
        html.push_str(&format!("<p class=error>{}</p>", escape(error)));
    }
    let display = &summary["scenes"][0]["display"];
    if let Some(renderer) = display["renderer"].as_str() {
        html.push_str(&format!("<p>{} · {} · {}<br>R + G counts swaps, not physical scanout. Repeated holds do not fill refresh slots. — means unavailable.</p>",escape(renderer),escape(display["driver"].as_str().unwrap_or_default()),escape(display["shader"].as_str().unwrap_or_default())));
    }
    for (index, scene) in summary["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        html.push_str(&section(
            root,
            scene["take"]
                .as_u64()
                .map_or(index + 1, |take| take as usize),
            scene,
        ));
    }
    html.push_str(
        "<footer>Private local results. Share only the reviewed QA export.</footer></main>",
    );
    atomic_write(&safe_join(root, "report.html")?, html.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_titles_actions_and_capture_names_cannot_inject_markup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let text = "<script>bad()</script>";
        write(
            dir.path(),
            &json!({"error":text,"scenes":[{"title":text,"actions":[{"kind":text}],"captures":{"shots":[{"file":"../../bad.png","kind":text}]}}]}),
        )?;
        let html = std::fs::read_to_string(dir.path().join("report.html"))?;
        assert!(!html.contains(text) && !html.contains("../../bad.png"));
        assert!(html.contains("&lt;script&gt;"));
        Ok(())
    }
}
