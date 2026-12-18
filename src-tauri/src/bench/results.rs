use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

pub(super) fn summarize(
    root: &Path,
    take: &super::recipe::Take,
    headless: bool,
    diagnostics: super::Diagnostics,
) -> Result<Value> {
    let read = |name: &str| crate::storage::read_json::<Value>(&root.join(format!("{name}.json")));
    let window: Window = crate::storage::read_json(&root.join("window.json"))?;
    ensure!(
        window.end_ns.checked_sub(window.start_ns) == Some(take.duration_ms * 1_000_000),
        "Unexpected window length"
    );
    let ticks = window.capture(&root.join("ticks.csv"), false)?;
    let host = read("server-done")?;
    ensure!(host["lost"] == 0, "Lost server samples");
    let mut counters = host["counters"]
        .as_object()
        .context("Missing workload counters")?
        .clone();
    let mut summary = json!({"schema":2,"id":take.scene.id,"title":take.scene.title,"revision":take.scene.revision,"window":window,"ticks":ticks,"prepared":read("prepared")?,"headless":headless});
    if let Some(suite) = &take.suite {
        summary["suite"] = json!(suite);
    }
    summary["server"] = super::telemetry::sampler(root, &window, "server", diagnostics)?;
    summary["actions"] = read("actions")?;
    if !headless {
        let client = read("client-done")?;
        ensure!(client["lost"] == 0, "Lost client samples");
        counters.extend(
            client["counters"]
                .as_object()
                .context("Missing client counters")?
                .clone(),
        );
        summary["frames"] = window.capture(&root.join("frames.csv"), true)?;
        summary["display"] = read("display")?;
        summary["startup"] = read("warmed")?;
        summary["lod"] = read("lod")?;
        ensure!(client["flowLost"] == 0, "Missing or lost AuramFlow samples");
        summary["client"] = super::telemetry::sampler(root, &window, "client", diagnostics)?;
        summary["flow"] = super::telemetry::flow(root, &window)?;
        if diagnostics.screenshots {
            summary["captures"] = super::telemetry::captures(root, &window)?;
        }
        if take.scene.assertions.contains_key("moving") {
            ensure!(
                counters["motion"].as_u64().unwrap_or_default() > 0,
                "No camera movement"
            );
        }
    }
    for (key, minimum) in &take.scene.assertions {
        let actual = counters
            .get(key)
            .and_then(Value::as_u64)
            .with_context(|| format!("No evidence for {key}"))?;
        ensure!(
            actual >= *minimum,
            "Expected {key} >= {minimum}, recorded {actual}"
        );
    }
    if let Some(products) = counters.get("products").and_then(Value::as_u64) {
        summary["productsPerSecond"] = json!(products as f64 * 1000. / take.duration_ms as f64);
    }
    if take.scene.fixture == super::recipe::Fixture::Crossing {
        let arrival = counters["destinationns"]
            .as_u64()
            .context("Missing arrival timestamp")?;
        let departure = counters["traversens"]
            .as_u64()
            .context("Missing traversal timestamp")?;
        ensure!(
            departure >= window.start_ns && arrival >= departure && arrival < window.end_ns,
            "No usable destination frame after portal transit inside window"
        );
        summary["transitionMs"] = json!(millis(arrival - departure));
    }
    summary["counters"] = Value::Object(counters);
    summary["status"] = json!("complete");
    Ok(summary)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Window {
    pub start_ns: u64,
    pub end_ns: u64,
}

impl Window {
    pub fn capture(&self, path: &Path, frames: bool) -> Result<Value> {
        let lines = BufReader::new(File::open(path)?);
        self.read(lines, frames)
            .with_context(|| format!("Invalid capture {}", path.display()))
    }

    fn read(&self, file: impl BufRead, frames: bool) -> Result<Value> {
        ensure!(self.start_ns < self.end_ns, "Invalid sampling window");
        let mut lines = file.lines();
        ensure!(
            lines.next().transpose()?.as_deref() == Some("start_ns,end_ns"),
            "Missing event header"
        );
        let mut previous = None;
        let mut first = None;
        let mut samples = Vec::new();
        let mut spikes = Vec::new();
        let mut tick_end = self.start_ns;
        let mut longest_gap = (0, 0);
        let mut record_gap = |from: u64, until: u64| {
            let duration = until.saturating_sub(from);
            if duration > longest_gap.0 {
                longest_gap = (duration, from - self.start_ns);
            }
        };
        let mut count = 0u64;
        for row in lines {
            let row = row?;
            let (start, end) = row.split_once(',').context("Truncated sample")?;
            let start = start.parse::<u64>()?;
            let end = end.parse::<u64>()?;
            ensure!(
                start >= self.start_ns && start < self.end_ns && end >= start,
                "Sample outside window"
            );
            if let Some(last) = previous {
                ensure!(start > last, "Non-monotonic clock");
            }
            let span = if frames {
                previous.map(|last| (last, start - last))
            } else {
                ensure!(start >= tick_end, "Overlapping server ticks");
                record_gap(tick_end, start);
                tick_end = end;
                Some((start, end - start))
            };
            if let Some((stamp, duration)) = span {
                samples.push(duration);
                if spikes.len() < 8 || spikes.last().is_some_and(|&(slow, _)| duration > slow) {
                    spikes.push((duration, stamp - self.start_ns));
                    spikes.sort_unstable_by(|left, right| right.0.cmp(&left.0));
                    spikes.truncate(8);
                }
            }
            first.get_or_insert(start);
            previous = Some(start);
            count += 1;
        }
        let first = first.context("Empty capture")?;
        let last = previous.context("Empty capture")?;
        let mut result = json!({"count":count,"rate":count as f64*1e9/(self.end_ns-self.start_ns) as f64,
            "firstDelayMs":millis(first-self.start_ns), "endGapMs":millis(self.end_ns-last),
            "spikes":spikes.into_iter().map(|(duration, offset)| json!({"atMs":millis(offset),"ms":millis(duration)})).collect::<Vec<_>>(),
            "durationMs":distribution(samples,frames)});
        if !frames {
            record_gap(tick_end, self.end_ns);
            result["longestGap"] = json!({"ms":millis(longest_gap.0),"atMs":millis(longest_gap.1)});
        }
        Ok(result)
    }
}

fn millis(ns: u64) -> f64 {
    ns as f64 / 1e6
}

pub(super) fn distribution(mut samples: Vec<u64>, frames: bool) -> Value {
    let count = samples.len();
    if count == 0 {
        return Value::Null;
    }
    samples.sort_unstable();
    let mean =
        |times: &[u64]| times.iter().map(|time| millis(*time)).sum::<f64>() / times.len() as f64;
    let percentile = |permille: usize| millis(samples[(count * permille).div_ceil(1000) - 1]);
    let low = |minimum: usize| {
        (frames && count >= minimum)
            .then(|| 1000. / mean(&samples[count - count.div_ceil(minimum)..]))
    };
    json!({"samples":count,"mean":mean(&samples),"p50":percentile(500),"p95":percentile(950),"p99":percentile(990),"p999":percentile(999),"max":percentile(1000),
        "over50":samples.iter().filter(|time|**time>50_000_000).count(),"over100":samples.iter().filter(|time|**time>100_000_000).count(),"low1Fps":low(100),"low01Fps":low(1000)})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_real_stalls_even_when_render_work_is_short() {
        let window = Window {
            start_ns: 10,
            end_ns: 200_000_010,
        };
        let trace = b"start_ns,end_ns\n10,20\n150000010,150000015\n";
        let frames = window.read(&trace[..], true).unwrap();
        let ticks = window.read(&trace[..], false).unwrap();
        assert_eq!(frames["durationMs"]["over100"], 1);
        assert_eq!(frames["rate"], 10.0);
        assert_eq!(ticks["durationMs"]["over100"], 0);
        assert_eq!(ticks["endGapMs"], 50.0);
        assert_eq!(ticks["longestGap"]["ms"], 149.99999);
        assert!(frames.get("longestGap").is_none());
    }

    #[test]
    fn reports_gaps_at_window_edges_without_counting_tick_work() -> Result<()> {
        let window = Window {
            start_ns: 100_000_000,
            end_ns: 500_000_000,
        };
        let trace = b"start_ns,end_ns\n110000000,120000000\n160000000,175000000\n";
        let ticks = window.read(&trace[..], false)?;
        assert_eq!(ticks["longestGap"], json!({"ms":325.,"atMs":75.}));
        let overrun = b"start_ns,end_ns\n180000000,620000000\n";
        let ticks = window.read(&overrun[..], false)?;
        assert_eq!(ticks["longestGap"], json!({"ms":80.,"atMs":0.}));
        assert_eq!(ticks["durationMs"]["max"], 440.);
        Ok(())
    }

    #[test]
    fn lows_need_enough_events_and_use_slowest_tail_mean() {
        let mut sample = vec![10_000_000; 998];
        sample.extend([30_000_000, 90_000_000]);
        let values = distribution(sample, true);
        assert_eq!(values["low1Fps"], 50.0);
        assert_eq!(values["low01Fps"], 1000. / 90.);
        assert!(distribution(vec![100; 99], true)["low1Fps"].is_null());
    }

    #[test]
    fn rejects_missing_backward_and_outside_samples() {
        let window = Window {
            start_ns: 100,
            end_ns: 200,
        };
        for invalid in [
            "",
            "100,99",
            "150,151\n140,160",
            "110,140\n130,150",
            "200,201",
            "99,101",
            "101,",
        ] {
            assert!(window
                .read(format!("start_ns,end_ns\n{invalid}").as_bytes(), false)
                .is_err());
        }
        assert!(window.read(&b"start_ns,end_ns\n199,220"[..], false).is_ok());
    }
}
