use crate::storage::{read_json, safe_join};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{io::Write, path::Path};

fn fields(source: &Value, names: &[&str]) -> Value {
    let mut result = json!({});
    for &key in names {
        if source[key].is_number() || source[key].is_boolean() {
            result[key] = source[key].clone();
        }
    }
    result
}

fn known(value: &Value, names: &[&str]) -> Value {
    names
        .iter()
        .find(|name| value == **name)
        .map_or(Value::Null, |name| json!(name))
}

fn model(value: &Value, pattern: &str) -> Value {
    let Some(name) = value.as_str() else {
        return Value::Null;
    };
    regex::Regex::new(pattern)
        .ok()
        .and_then(|matcher| matcher.find(name))
        .map_or(Value::Null, |matched| json!(matched.as_str()))
}

fn distribution(source: &Value) -> Value {
    fields(
        source,
        &[
            "samples", "mean", "p50", "p95", "p99", "p999", "max", "over50", "over100", "low1Fps",
            "low01Fps",
        ],
    )
}

fn scene(value: &Value) -> Value {
    let mut data = fields(
        value,
        &[
            "take",
            "revision",
            "headless",
            "transitionMs",
            "productsPerSecond",
        ],
    );
    if value["suite"].is_object() {
        data["suite"] = fields(&value["suite"], &["revision"]);
        data["suite"]["id"] = known(
            &value["suite"]["id"],
            &["consumer", "reference", "endurance", "workshop"],
        );
    }
    data["id"] = known(
        &value["id"],
        &[
            "overworld.flyby",
            "overworld.frontier",
            "overworld.lod",
            "factory.megabase",
            "portals.crossing",
            "portals.recursion",
            "flow.whiplash",
            "airship.harbour",
            "miniature.city",
            "weather.storm",
        ],
    );
    for clock in ["frames", "ticks"] {
        if value[clock].is_object() {
            data[clock] = fields(
                &value[clock],
                &["count", "rate", "firstDelayMs", "endGapMs"],
            );
            data[clock]["durationMs"] = distribution(&value[clock]["durationMs"]);
        }
    }
    if value["ticks"]["longestGap"].is_object() {
        data["ticks"]["longestGap"] = fields(&value["ticks"]["longestGap"], &["ms", "atMs"]);
    }
    for side in ["client", "server"] {
        if value[side].is_object() {
            data[side] = fields(
                &value[side],
                &[
                    "samples",
                    "missed",
                    "cpuThreads",
                    "systemBytes",
                    "maxHeapBytes",
                ],
            );
            data[side]["resources"] = fields(
                &value[side]["resources"],
                &[
                    "peakRssBytes",
                    "peakHeapBytes",
                    "peakThreads",
                    "gcCount",
                    "gcMs",
                    "sampleSpanNs",
                    "processCpuNs",
                    "gameCpuNs",
                    "peakChunks",
                    "peakEntities",
                    "peakMeshes",
                ],
            );
        }
    }
    let display = &value["display"];
    data["display"] = fields(
        display,
        &[
            "shaderActive",
            "fullscreen",
            "renderDistance",
            "effectiveDistance",
            "simulationDistance",
            "fov",
            "refreshHz",
            "visible",
            "focused",
        ],
    );
    data["display"]["gpu"] = model(
        &display["renderer"],
        r"(?i)\b(Apple M[1-9][0-9]?(?: Pro| Max| Ultra)?|(?:NVIDIA )?GeForce (?:RTX|GTX) [0-9]{3,4}(?: Ti| SUPER)?|(?:AMD )?Radeon (?:RX )?[0-9]{3,4}(?: XT| XTX|M)?|Intel(?:\(R\))? Arc(?:\(TM\))? [AB][0-9]{3})\b",
    );
    data["display"]["graphics"] = known(&display["graphics"], &["FAST", "FANCY", "FABULOUS"]);
    data["startup"] = fields(
        &value["startup"],
        &["width", "height", "cap", "vsync", "warmFrames"],
    );
    data["counters"] = fields(
        &value["counters"],
        &[
            "products",
            "shafts",
            "views",
            "nested",
            "geometry",
            "motion",
            "actions",
            "handframes",
            "stormframes",
            "shipframes",
            "generatedchunks",
            "previews",
        ],
    );
    let flow = &value["flow"];
    if flow.is_object() {
        data["flow"] = fields(
            flow,
            &[
                "real",
                "generated",
                "holds",
                "produced",
                "dropped",
                "failed",
                "late",
                "realFps",
                "generatedFps",
                "presentedFps",
                "holdFps",
                "producedFps",
            ],
        );
        for key in ["sourceAgeMs", "queueMs", "swapIntervalMs", "warpGpuMs"] {
            data["flow"][key] = distribution(&flow[key]);
        }
        data["flow"]["deadlines"] = json!(flow["deadlines"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| fields(row, &["hz", "slots", "met", "missed", "fraction"]))
            .collect::<Vec<_>>());
    }
    data
}

fn reviewed(summary: &Value, inputs: &Value) -> Value {
    let mut data = fields(summary, &["hidden", "headless", "fixture"]);
    data["schema"] = json!(1);
    data["platform"] = known(&inputs["platform"], &["macos", "windows", "linux"]);
    data["cpu"] = model(
        &inputs["cpu"],
        r"(?i)\b(Apple M[1-9][0-9]?(?: Pro| Max| Ultra)?|AMD Ryzen [3579] [0-9]{4}(?:X3D|XT|X|HX|HS|G|U)?|Intel(?:\(R\))? Core(?:\(TM\))? (?:i[3579]-|Ultra [3579] )[0-9]{3,5}(?:KF|KS|K|HX|H|U|F)?)\b",
    );
    data["release"] = model(&inputs["release"]["name"], r"^[0-9]{1,10}$");
    data["arch"] = known(&inputs["arch"], &["aarch64", "x86_64"]);
    data["diagnostics"] = fields(&summary["diagnostics"], &["screenshots", "jfr"]);
    data["diagnostics"]["profile"] = known(
        &summary["diagnostics"]["profile"],
        &["clean", "both", "server", "client", "alloc"],
    );
    data["settings"] = fields(
        &inputs["flow"],
        &["enabled", "nativeOnly", "target", "depth"],
    );
    data["settings"]["preset"] = known(
        &inputs["flow"]["preset"],
        &["QUALITY", "PERFORMANCE", "CUSTOM"],
    );
    for key in ["buildSha256", "worldSha256"] {
        if let Some(hash) = inputs[key]
            .as_str()
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            data[key] = json!(hash);
        }
    }
    data["scenes"] = json!(summary["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(scene)
        .collect::<Vec<_>>());
    data
}

pub fn export(root: &Path, output: &Path) -> Result<Value> {
    let summary: Value = read_json(&safe_join(root, "summary.json")?)?;
    ensure!(
        summary["status"] == "complete" && summary["scenes"].is_array(),
        "Select one completed benchmark run"
    );
    let inputs: Value = read_json(&safe_join(root, "inputs.json")?)?;
    let mut temp = tempfile::NamedTempFile::new_in(
        output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut zip = zip::ZipWriter::new(&mut temp);
    zip.start_file(
        "aurambench-qa.json",
        zip::write::SimpleFileOptions::default(),
    )?;
    zip.write_all(&serde_json::to_vec_pretty(&reviewed(&summary, &inputs))?)?;
    zip.finish()?;
    temp.persist_noclobber(output)
        .context("Choose a new QA export filename")?;
    Ok(json!({"schema":1,"status":"complete","output":output,"bytes":output.metadata()?.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_reviewed_fields_and_recognized_models_leave_the_machine() {
        let source = json!({"error":"private","output":"/private/save","diagnostics":{"profile":"private"},"scenes":[{"title":"private","id":"private","client":{"resources":{"peakThreads":"private"}},"display":{"renderer":"Apple M4 Max private","driver":"private"},"frames":{"count":7,"rate":{"token":"private"}},"flow":{"deadlines":[{"hz":120,"address":"private"}]},"shots":["private"]}]});
        let bundle = reviewed(
            &source,
            &json!({"platform":"private","cpu":"AMD Ryzen 7 9800X3D private","release":{"name":"2083 private"},"files":{"private":42},"worldSha256":"private"}),
        );
        assert!(!bundle.to_string().contains("private"));
        assert_eq!(bundle["scenes"][0]["frames"]["count"], 7);
        assert_eq!(bundle["scenes"][0]["display"]["gpu"], "Apple M4 Max");
        assert_eq!(bundle["cpu"], "AMD Ryzen 7 9800X3D");
        assert!(bundle["release"].is_null());
    }

    #[test]
    fn stock_suites_and_numeric_releases_survive_export() {
        let bundle = reviewed(
            &json!({"scenes":[{"suite":{"id":"consumer","revision":1}},{"suite":{"id":"my.private.base","revision":2}}]}),
            &json!({"release":{"name":"2083"},"cpu":"Apple M4 Max"}),
        );
        assert_eq!(bundle["release"], "2083");
        assert_eq!(
            bundle["scenes"][0]["suite"],
            json!({"id":"consumer","revision":1})
        );
        assert!(bundle["scenes"][1]["suite"]["id"].is_null());
        assert_eq!(bundle["cpu"], "Apple M4 Max");
    }
}
