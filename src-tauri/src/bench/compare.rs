use super::experiment::Manifest;
use crate::storage::{read_json, safe_join};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

struct Trial {
    scenes: Vec<Value>,
    conditions: Value,
    variant: Value,
    files: Value,
}

fn trial(root: &Path) -> Result<Trial> {
    let read = |name| read_json::<Value>(&safe_join(root, name)?);
    let summary = read("summary.json")?;
    ensure!(
        summary["status"] == "complete",
        "Incomplete run: {}",
        root.display()
    );
    let manifest = Manifest::read(&safe_join(root, "manifest.json")?, None)?;
    let mut inputs = read("inputs.json")?;
    let plan = read("plan.json")?;
    let scenes = summary["scenes"]
        .as_array()
        .context("Missing measured scenes")?
        .clone();
    ensure!(scenes.len() == manifest.takes.len(), "Partial playlist");
    let mut environment = Vec::new();
    for (scene, take) in scenes.iter().zip(&manifest.takes) {
        ensure!(
            scene["id"] == take.scene.id && scene["status"] == "complete",
            "Scene does not match manifest"
        );
        let start = &scene["startup"];
        let mut display = scene["display"].clone();
        if manifest.hidden {
            if let Some(settings) = display.as_object_mut() {
                settings.remove("refreshHz");
            }
        }
        environment.push(json!({"display":display,"cache":scene["lod"]["cache"],"width":start["width"],"height":start["height"],"cap":start["cap"],"vsync":start["vsync"],"java":scene["server"]["java"],"clientJava":scene["client"]["java"]}));
    }
    let conditions = json!({"routes":manifest.takes,"world":inputs["worldSha256"],"versions":inputs["versions"],"seed":inputs["seed"],"warmup":manifest.warmup,"hidden":manifest.hidden,"headless":manifest.headless,"fixture":plan["fixture"],"platform":inputs["platform"],"arch":inputs["arch"],"cpu":inputs["cpu"],"memory":[plan["clientMiB"],plan["serverMiB"],plan["systemMiB"]],"environment":environment,"probes":inputs["probes"]});
    let variant = json!({"build":inputs["buildSha256"],"candidate":manifest.candidate,"settings":manifest.settings,"diagnostics":manifest.diagnostics});
    Ok(Trial {
        scenes,
        conditions,
        variant,
        files: inputs["files"].take(),
    })
}

fn group(root: &Path, condition: usize) -> Result<Vec<Trial>> {
    let summary: Value = read_json(&safe_join(root, "summary.json")?)?;
    ensure!(summary["status"] == "complete", "Series is incomplete");
    let Some(runs) = summary["runs"].as_array() else {
        ensure!(condition == 1, "A single run has only one condition");
        return Ok(vec![trial(root)?]);
    };
    let mut trials = Vec::new();
    for run in runs.iter().filter(|run| run["condition"] == condition) {
        let name = format!("condition-{condition}-r{}", trials.len() + 1);
        ensure!(run["directory"] == name, "Invalid repetition order");
        trials.push(trial(&safe_join(root, &name)?)?);
    }
    ensure!(
        !trials.is_empty() && summary["repeat"] == trials.len(),
        "Missing repetitions for condition {condition}"
    );
    Ok(trials)
}

fn spread(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    let count = samples.len();
    if count == 0 {
        return Value::Null;
    }
    let median = (samples[(count - 1) / 2] + samples[count / 2]) / 2.;
    json!({"median":median,"min":samples[0],"max":samples[count-1],"n":count,"values":samples})
}

fn delta(baseline: Vec<f64>, candidate: Vec<f64>, eligible: bool) -> Value {
    let left = spread(baseline);
    let right = spread(candidate);
    let Some(change) = left["median"]
        .as_f64()
        .zip(right["median"].as_f64())
        .map(|(before, after)| after - before)
    else {
        return Value::Null;
    };
    let overlap = left["min"].as_f64() <= right["max"].as_f64()
        && right["min"].as_f64() <= left["max"].as_f64();
    let evidence =
        if !eligible || left["n"].as_u64().unwrap_or(0) < 3 || right["n"].as_u64().unwrap_or(0) < 3
        {
            "insufficient"
        } else if overlap {
            "overlapping-ranges"
        } else {
            "separated-ranges"
        };
    json!({"baseline":left,"candidate":right,"delta":change,"evidence":evidence})
}

fn differences(before: &Value, after: &Value) -> BTreeSet<String> {
    [before, after]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|object| object.keys())
        .filter(|key| before[*key] != after[*key])
        .cloned()
        .collect()
}

pub fn compare(
    baseline: &Path,
    candidate: &Path,
    left: usize,
    right: usize,
    frame_limit: Option<f64>,
    tick_limit: Option<f64>,
) -> Result<Value> {
    let before = group(baseline, left)?;
    let after = group(candidate, right)?;
    assess(&before, &after, frame_limit, tick_limit)
}

fn assess(
    before: &[Trial],
    after: &[Trial],
    frame_limit: Option<f64>,
    tick_limit: Option<f64>,
) -> Result<Value> {
    let first = &before[0];
    let last = &after[0];
    let mut mismatches = differences(&first.conditions, &last.conditions);
    let mut notes = Vec::new();
    if first.conditions["hidden"] == true {
        let mut rates = BTreeSet::new();
        let mut unknown = false;
        for scene in before.iter().chain(after).flat_map(|trial| &trial.scenes) {
            match scene["display"]["refreshHz"].as_u64() {
                Some(hz) if hz > 0 => {
                    rates.insert(hz);
                }
                _ => unknown = true,
            }
        }
        if rates.len() > 1 {
            mismatches.insert("refreshHz".into());
        }
        if unknown {
            notes.push("Monitor refresh unavailable for some hidden windows. Compare throughput only, not display pacing.");
        }
    }
    if first.conditions["world"].is_null() && first.conditions["seed"].is_number() {
        notes.push("Seeded local terrain, not an identical snapshot.");
    }
    let changed = differences(&first.files, &last.files);
    for file in &changed {
        let relative = file.split_once('/').map(|(_, name)| name).unwrap_or(file);
        let deliberate = first.variant["settings"] != last.variant["settings"]
            && file == "client/config/auramflow.json"
            || [first, last].iter().any(|run| {
                run.variant["candidate"][relative] == run.files[file] && run.files[file].is_string()
            });
        if !deliberate {
            mismatches.insert("undeclared files".into());
        }
    }
    for set in [before, after] {
        for run in &set[1..] {
            mismatches.extend(differences(&set[0].conditions, &run.conditions));
            if set[0].variant != run.variant || set[0].files != run.files {
                mismatches.insert("condition drift".into());
            }
        }
    }
    if first.variant["diagnostics"] != last.variant["diagnostics"] {
        mismatches.insert("diagnostics".into());
    }
    let matched = mismatches.is_empty();
    let enough = matched && before.len() >= 3 && after.len() >= 3;
    let mut scenes = Vec::new();
    let mut regressions = Vec::new();
    let mut inconclusive = false;
    for (index, scene) in first.scenes.iter().enumerate() {
        let mut result = json!({"take":index+1,"id":scene["id"]});
        for (metric, key, limit) in [
            ("frameMs", "/frames/durationMs/mean", frame_limit),
            ("tickMs", "/ticks/durationMs/mean", tick_limit),
            ("frameP99Ms", "/frames/durationMs/p99", None),
            ("tickP99Ms", "/ticks/durationMs/p99", None),
            ("tps", "/ticks/rate", None),
            ("maxTickGapMs", "/ticks/longestGap/ms", None),
            ("nativeFps", "/frames/rate", None),
            ("presentedFps", "/flow/presentedFps", None),
            ("generatedFps", "/flow/generatedFps", None),
            ("realFps", "/flow/realFps", None),
            ("holds", "/flow/holds", None),
            ("sourceAgeP95Ms", "/flow/sourceAgeMs/p95", None),
            ("pacingP99Ms", "/flow/swapIntervalMs/p99", None),
            ("productsPerSecond", "/productsPerSecond", None),
            ("transitionMs", "/transitionMs", None),
            ("frames", "/frames/count", None),
            ("ticks", "/ticks/count", None),
        ] {
            let values = |set: &[Trial]| {
                set.iter()
                    .filter_map(|run| run.scenes.get(index))
                    .filter(|take| take["id"] == scene["id"])
                    .filter_map(|take| take.pointer(key)?.as_f64())
                    .collect::<Vec<_>>()
            };
            let data = delta(values(before), values(after), enough);
            if let Some(limit) = limit {
                ensure!(
                    limit.is_finite() && limit >= 0.,
                    "Expected a nonnegative threshold in milliseconds"
                );
                if !enough || data.is_null() || data["evidence"] == "insufficient" {
                    inconclusive = true;
                } else if data["delta"].as_f64().is_some_and(|change| change > limit) {
                    if data["evidence"] == "separated-ranges" {
                        regressions.push(json!({"take":index+1,"metric":metric,"limitMs":limit}));
                    } else {
                        inconclusive = true;
                    }
                }
            }
            if !data.is_null() {
                result[metric] = data;
            }
        }
        scenes.push(result);
    }
    let status = if !regressions.is_empty() {
        "regression"
    } else if inconclusive {
        "inconclusive"
    } else {
        "complete"
    };
    Ok(
        json!({"schema":1,"status":status,"matched":matched,"sufficientRepeats":enough,"baseline":first.variant,"candidate":last.variant,"repeats":[before.len(),after.len()],"changedFiles":changed,"mismatches":mismatches,"notes":notes,"scenes":scenes,"regressions":regressions}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_require_matching_repetitions_and_available_metrics() -> Result<()> {
        let group = |ms: u64| {
            (0..3)
                .map(|_| Trial {
                    scenes: vec![json!({"id":"flight","frames":{"durationMs":{"mean":ms}}})],
                    conditions: json!({"world":"reference"}),
                    variant: json!({"settings":"pack"}),
                    files: json!({}),
                })
                .collect::<Vec<_>>()
        };
        let before = group(14);
        let mut after = group(17);
        let check = |runs: &[Trial]| assess(&before, runs, Some(2.), None);
        assert_eq!(check(&after)?["status"], "regression");
        assert_eq!(check(&after[..1])?["status"], "inconclusive");
        assert_eq!(
            assess(&before, &after, Some(3.), None)?["status"],
            "complete"
        );
        assert_eq!(
            assess(&before, &after, None, Some(0.))?["status"],
            "inconclusive"
        );
        after[2].conditions["world"] = json!("other");
        assert_eq!(check(&after)?["mismatches"], json!(["world"]));
        assert_eq!(check(&after)?["status"], "inconclusive");
        Ok(())
    }

    #[test]
    fn reports_absolute_medians_without_calling_noise_a_win() {
        let metrics = delta(vec![16., 17., 18.], vec![20., 15., 14.], true);
        assert_eq!(metrics["delta"], -2.);
        assert_eq!(metrics["evidence"], "overlapping-ranges");
        assert_eq!(delta(vec![1.], vec![5.], true)["evidence"], "insufficient");
        assert_eq!(
            delta(vec![1.; 3], vec![5.; 3], true)["evidence"],
            "separated-ranges"
        );
        assert!(delta(vec![], vec![5.], false).is_null());
    }
}
