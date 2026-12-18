use super::{
    results::{distribution, Window},
    Diagnostics, Profile,
};
use crate::storage;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

fn rows<const WIDTH: usize>(
    path: &Path,
    header: &str,
    mut consume: impl FnMut([i64; WIDTH]) -> Result<()>,
) -> Result<()> {
    let mut lines = BufReader::new(File::open(path)?).lines();
    ensure!(
        lines.next().transpose()?.as_deref() == Some(header),
        "Invalid header: {}",
        path.display()
    );
    for line in lines {
        let line = line?;
        let mut values = line.split(',');
        let mut row = [0; WIDTH];
        for field in &mut row {
            *field = values.next().context("Truncated telemetry")?.parse()?;
        }
        ensure!(values.next().is_none(), "Unexpected telemetry column");
        consume(row)?;
    }
    Ok(())
}

fn coverage(swaps: &[u64], duration: u64, hz: u64) -> Value {
    let mut previous = None;
    let mut met = 0;
    let slots = (duration as u128 * hz as u128).div_ceil(1_000_000_000) as u64;
    for &time in swaps {
        let slot = (time as u128 * hz as u128 / 1_000_000_000) as u64;
        if previous != Some(slot) {
            met += 1;
            previous = Some(slot);
        }
    }
    json!({"hz":hz,"slots":slots,"met":met,"missed":slots-met,"fraction":met as f64/slots as f64})
}

pub(super) fn flow(root: &Path, window: &Window) -> Result<Value> {
    let mut counts = [0u64; 8];
    let mut swaps = Vec::new();
    let mut ages = Vec::new();
    let mut queued = Vec::new();
    let mut gpu = Vec::new();
    let mut targets = BTreeSet::new();
    let mut refresh = BTreeSet::new();
    rows(
        &root.join("flow.csv"),
        "time_ns,type,id,submitted_ns,render_ns,phase_ppm,target_hz,refresh_hz,gpu_ns",
        |[stamp, code, _id, submitted, rendered, _phase, target, hz, cost]| {
            let time = u64::try_from(stamp)?;
            ensure!(
                (window.start_ns..window.end_ns).contains(&time),
                "Flow event outside window"
            );
            *counts
                .get_mut(code as usize)
                .context("Unknown Flow event")? += 1;
            if code == 7 {
                ensure!(cost > 0, "Stale GPU timer");
                gpu.push(cost as u64);
            }
            if code <= 2 {
                if target > 0 {
                    targets.insert(target as u64);
                }
                if hz > 0 {
                    refresh.insert(hz as u64);
                }
                if code != 2 {
                    let elapsed = time - window.start_ns;
                    ensure!(
                        swaps.last().is_none_or(|&prior| prior <= elapsed),
                        "Swap clock moved backwards"
                    );
                    swaps.push(elapsed);
                    if (1..=stamp).contains(&rendered) {
                        ages.push((stamp - rendered) as u64);
                    }
                    if (1..=stamp).contains(&submitted) {
                        queued.push((stamp - submitted) as u64);
                    }
                }
            }
            Ok(())
        },
    )?;
    let duration = window.end_ns - window.start_ns;
    let rate = |count: u64| count as f64 * 1e9 / duration as f64;
    let deadlines: Vec<_> = targets
        .union(&refresh)
        .copied()
        .chain([120, 360])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|hz| coverage(&swaps, duration, hz))
        .collect();
    let [real, generated, holds, produced, dropped, failed, late, _] = counts;
    ensure!(
        real + generated + holds + failed > 0,
        "No Flow presentation events"
    );
    let pacing = swaps.windows(2).map(|pair| pair[1] - pair[0]).collect();
    Ok(
        json!({"real":real,"generated":generated,"holds":holds,"produced":produced,"dropped":dropped,"failed":failed,"late":late,
        "realFps":rate(real),"generatedFps":rate(generated),"holdFps":rate(holds),"presentedFps":rate(real+generated),"producedFps":rate(produced),
        "targetHz":targets,"refreshHz":refresh,"deadlines":deadlines,"sourceAgeMs":distribution(ages,false),"queueMs":distribution(queued,false),
        "swapIntervalMs":distribution(pacing,true),"warpGpuMs":distribution(gpu,false)}),
    )
}

fn rss(root: &Path, window: &Window, side: &str) -> Result<Option<u64>> {
    let mut peak = None;
    let file = File::open(root.parent().context("Missing run")?.join("rss.csv"))?;
    for line in BufReader::new(file).lines().skip(1) {
        let line = line?;
        let mut fields = line.split(',');
        let time = fields.next().context("Missing timestamp")?.parse::<u64>()?;
        if fields.next() == Some(side) && (window.start_ns..window.end_ns).contains(&time) {
            let bytes = fields.next().context("Missing RSS")?.parse::<u64>()?;
            if bytes > 0 {
                peak = Some(peak.unwrap_or(0).max(bytes));
            }
        }
    }
    Ok(peak)
}

pub(super) fn sampler(
    root: &Path,
    window: &Window,
    side: &str,
    options: Diagnostics,
) -> Result<Value> {
    let mut summary: Value = storage::read_json(&root.join(format!("{side}-sampling.json")))?;
    let mut first = None;
    let mut last = [0; 12];
    let mut count = 0;
    let mut maxima = [-1; 12];
    rows(&root.join(format!("{side}-jvm.csv")),"time_ns,heap_bytes,committed_bytes,process_cpu_ns,game_cpu_ns,threads,gc_count,gc_ms,free_system_bytes,chunks,entities,meshes", |row:[i64;12]| {
        ensure!((window.start_ns..window.end_ns).contains(&(row[0] as u64)) && row[0]>last[0],"Invalid {side} sampling timeline");
        first.get_or_insert(row);
        last=row;
        count+=1;
        for (peak,value) in maxima.iter_mut().zip(row) {*peak=(*peak).max(value);}
        Ok(())
    })?;
    ensure!(summary["samples"] == count, "Lost {side} telemetry");
    let delta = |index: usize| {
        first.and_then(|start| {
            (count > 1 && start[index] >= 0 && last[index] >= start[index])
                .then(|| last[index] - start[index])
        })
    };
    let peak = |index: usize| (maxima[index] >= 0).then_some(maxima[index]);
    summary["resources"] = json!({"peakRssBytes":rss(root,window,side)?,"peakHeapBytes":peak(1),"peakThreads":peak(5),"gcCount":delta(6),"gcMs":delta(7),
        "sampleSpanNs":delta(0),"processCpuNs":delta(3),"gameCpuNs":delta(4),"peakChunks":peak(9),"peakEntities":peak(10),"peakMeshes":peak(11)});
    let profile = match options.profile {
        Profile::Clean => false,
        Profile::Client => side == "client",
        Profile::Server => side == "server",
        _ => true,
    };
    if profile {
        let data: Value = storage::read_json(&root.join(format!("{side}-profile.json")))?;
        let allocation = options.profile == Profile::Alloc;
        let mode = if allocation { "alloc" } else { "cpu" };
        let file = format!("{side}-{mode}.sparkprofile");
        let expected = if side == "server" {
            "Server thread"
        } else {
            "Render thread"
        };
        ensure!(
            data["file"] == file
                && data["present"] == true
                && data["expectedThread"] == expected
                && root.join(file).metadata()?.len() > 0,
            "Wrong Spark side or missing thread: {side}"
        );
        ensure!(
            if allocation {
                data["mode"] == "ALLOCATION"
            } else {
                data["mode"] == "EXECUTION" && data["interval"] == 4000
            },
            "Unexpected Spark mode or interval: {data}"
        );
        let start = data["startMs"].as_u64().context("Missing profile start")?;
        let stop = data["endMs"].as_u64().context("Missing profile end")?;
        let running = summary["runningNs"].as_u64().map(|ns| ns / 1_000_000);
        let tolerance = ((window.end_ns - window.start_ns) / 20_000_000).clamp(50, 500);
        ensure!(
            start.abs_diff(window.start_ns / 1_000_000) <= tolerance
                && running
                    .is_some_and(|time| time.abs_diff(window.start_ns / 1_000_000) <= tolerance)
                && stop.abs_diff(window.end_ns / 1_000_000) <= tolerance
                && start < stop,
            "{side} Spark recording missed window: {start}..{stop} ms, running at {running:?}"
        );
        summary["profile"] = data;
    }
    if options.jfr {
        let file = format!("{side}-window.jfr");
        ensure!(root.join(&file).metadata()?.len() > 0, "Empty JFR");
        summary["jfr"] = json!(file);
    }
    Ok(summary)
}

pub(super) fn captures(root: &Path, window: &Window) -> Result<Value> {
    let mut data: Value = storage::read_json(&root.join("captures.json"))?;
    let mut images = BTreeSet::new();
    let mut pairs = BTreeMap::new();
    let mut reals = 0;
    for shot in data["shots"]
        .as_array_mut()
        .context("Missing screenshots")?
    {
        let time = shot["timeNs"]
            .as_u64()
            .context("Missing capture timestamp")?;
        ensure!(
            (window.start_ns..window.end_ns).contains(&time),
            "Capture outside window"
        );
        let file = storage::safe_join(root, shot["file"].as_str().context("No image path")?)?;
        let hash = crate::runtime::file_sha256(&file)?;
        let id = shot["frameId"].as_u64().context("Missing capture frame")?;
        let marker = shot["markerMs"]
            .as_u64()
            .context("Missing capture marker")?;
        let pair = pairs.entry((marker, id)).or_insert([None, None]);
        let index = match shot["kind"].as_str() {
            Some("REAL") => {
                reals += 1;
                images.insert(hash.clone());
                0
            }
            Some("GENERATED") => 1,
            _ => anyhow::bail!("Not a real or generated capture"),
        };
        ensure!(
            pair[index].replace(hash.clone()).is_none(),
            "Duplicate capture entry"
        );
        shot["sha256"] = json!(hash);
    }
    let complete: Vec<_> = pairs
        .values()
        .filter_map(|pair| pair[0].as_ref().zip(pair[1].as_ref()))
        .collect();
    data["paired"] = json!(complete.len());
    data["identicalPairs"] = json!(complete
        .iter()
        .filter(|(real, generated)| real == generated)
        .count());
    data["distinctRealBuffers"] = json!(images.len());
    data["missingReal"] = json!(data["expected"].as_u64().unwrap_or(0).saturating_sub(reals));
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pairs_require_the_same_marker_and_frame_even_in_reverse_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        std::fs::write(root.join("a.png"), b"same")?;
        std::fs::write(root.join("b.png"), b"different")?;
        let shot = |id: u64, kind: &str, file: &str| json!({"frameId":id,"timeNs":11,"markerMs":1,"file":file,"kind":kind});
        storage::write_json(
            &root.join("captures.json"),
            &json!({"expected":2,"shots":[shot(3,"GENERATED","a.png"),shot(3,"REAL","a.png"),shot(4,"REAL","a.png"),shot(5,"GENERATED","b.png")]}),
        )?;
        let result = captures(
            root,
            &Window {
                start_ns: 10,
                end_ns: 12,
            },
        )?;
        assert_eq!(result["distinctRealBuffers"], 1);
        assert_eq!(result["paired"], 1);
        assert_eq!(result["identicalPairs"], 1);
        Ok(())
    }

    #[test]
    fn late_recordings_and_missing_samples_cannot_pass() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("take-1");
        std::fs::create_dir(&root)?;
        std::fs::write(
            dir.path().join("rss.csv"),
            "time_ns,side,bytes\n1100000000,server,300\n",
        )?;
        std::fs::write(root.join("server-jvm.csv"),"time_ns,heap_bytes,committed_bytes,process_cpu_ns,game_cpu_ns,threads,gc_count,gc_ms,free_system_bytes,chunks,entities,meshes\n1100000000,10,20,30,5,8,0,0,18,8,4,-1\n1800000000,9,20,70,22,7,1,60,15,10,8,-1\n")?;
        let window = Window {
            start_ns: 1_000_000_000,
            end_ns: 2_000_000_000,
        };
        let sample = |options| sampler(&root, &window, "server", options);
        storage::write_json(&root.join("server-sampling.json"), &json!({"samples":3}))?;
        assert!(sample(Diagnostics::default()).is_err());
        storage::write_json(&root.join("server-sampling.json"), &json!({"samples":2}))?;
        let resources = sample(Diagnostics::default())?["resources"].clone();
        assert_eq!(resources["gcMs"], 60);
        assert_eq!(resources["peakRssBytes"], 300);
        assert!(resources["peakMeshes"].is_null());
        std::fs::write(root.join("server-cpu.sparkprofile"), b"fixture")?;
        storage::write_json(
            &root.join("server-profile.json"),
            &json!({"file":"server-cpu.sparkprofile","present":true,"expectedThread":"Server thread","mode":"EXECUTION","interval":4000,"startMs":1200,"endMs":2000}),
        )?;
        assert!(sample(Diagnostics {
            profile: Profile::Server,
            ..Default::default()
        })
        .unwrap_err()
        .to_string()
        .contains("missed window"));
        Ok(())
    }
    #[test]
    fn a_burst_cannot_fill_a_stall_or_count_a_hold() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("flow.csv"),"time_ns,type,id,submitted_ns,render_ns,phase_ppm,target_hz,refresh_hz,gpu_ns\n100,3,0,0,0,0,0,0,0\n200,0,1,150,120,0,120,360,0\n210,1,1,150,120,222,120,360,0\n230,4,0,0,0,0,0,0,0\n11000000,2,1,150,120,0,120,360,0\n90000000,0,2,90000,0,0,120,360,0\n")?;
        let data = flow(
            dir.path(),
            &Window {
                start_ns: 100,
                end_ns: 1_000_000_100,
            },
        )?;
        assert_eq!(data["presentedFps"], 3.0);
        assert_eq!(data["holds"], 1);
        assert_eq!(data["dropped"], 1);
        assert_eq!(data["deadlines"][0]["missed"], 118);
        assert_eq!(data["deadlines"][1]["missed"], 358);
        assert_eq!(data["sourceAgeMs"]["samples"], 2);
        assert!(data["warpGpuMs"].is_null());
        Ok(())
    }
}
