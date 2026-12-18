use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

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
                if frames {
                    samples.push(start - last);
                }
            }
            if !frames {
                samples.push(end - start);
            }
            first.get_or_insert(start);
            previous = Some(start);
            count += 1;
        }
        let first = first.context("Empty capture")?;
        let last = previous.context("Empty capture")?;
        Ok(
            json!({"count":count,"rate":count as f64*1e9/(self.end_ns-self.start_ns) as f64,
            "firstDelayMs":millis(first-self.start_ns), "endGapMs":millis(self.end_ns-last),
            "durationMs":distribution(samples,frames)}),
        )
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
