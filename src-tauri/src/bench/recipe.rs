use crate::storage;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Fixture {
    Terrain,
    Frontier,
    Factory,
    Crossing,
    Mirrors,
    Miniature,
    Airship,
    Storm,
    Whiplash,
    Authored,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Keyframe {
    at_ms: u64,
    pose: [f64; 5],
    ease: Easing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Easing {
    Linear,
    Smooth,
    Hold,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Marker {
    at_ms: u64,
    label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Action {
    tick: u64,
    kind: ActionKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ActionKind {
    Swing,
    Sparks,
    Lightning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Weather {
    Clear,
    Rain,
    Thunder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Reset {
    Rebuild,
    FreshWorld,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scene {
    pub schema: u32,
    pub id: String,
    pub revision: u32,
    pub title: String,
    pub fixture: Fixture,
    pub dimension: String,
    pub seed: i64,
    pub seconds: u64,
    pub warm_ms: u64,
    pub sample_ms: u64,
    pub margin: u16,
    pub time: u32,
    weather: Weather,
    reset: Reset,
    pub fov: Option<u16>,
    pub looping: bool,
    pub route: Vec<Keyframe>,
    actions: Vec<Action>,
    captures: Vec<Marker>,
    requires: Vec<String>,
    pub assertions: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Take {
    pub scene: Scene,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<SuiteRevision>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuiteRevision {
    pub id: String,
    pub revision: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub schema: u32,
    pub id: String,
    pub revision: u32,
    pub scenes: Vec<String>,
}

pub(super) fn identifier(name: &str) -> bool {
    (1..=72).contains(&name.len())
        && name.starts_with(|letter: char| letter.is_ascii_lowercase())
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_.".contains(&byte)
        })
}

impl Scene {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == 1
                && self.revision > 0
                && identifier(&self.id)
                && (1..=96).contains(&self.title.len()),
            "Invalid scene identity or version"
        );
        let (namespace, path) = self
            .dimension
            .split_once(':')
            .context("Expected namespace:dimension")?;
        ensure!(
            identifier(namespace) && path.split('/').all(identifier),
            "Invalid dimension"
        );
        ensure!(
            self.time < 24000 && self.fov.is_none_or(|angle| (30..=110).contains(&angle)),
            "Invalid day time or field of view"
        );
        ensure!(
            (1..=86400).contains(&self.seconds)
                && (1000..=300000).contains(&self.warm_ms)
                && (250..=10000).contains(&self.sample_ms)
                && self.margin <= 256,
            "Invalid duration, margin or sampling interval"
        );
        ensure!(
            (2..=16384).contains(&self.route.len())
                && self.route[0].at_ms == 0
                && self
                    .route
                    .windows(2)
                    .all(|pair| pair[0].at_ms < pair[1].at_ms),
            "Route must begin at 0 and advance strictly"
        );
        let period = self.route.last().context("Empty route")?.at_ms;
        ensure!(
            (1000..=86400000).contains(&period),
            "Route must span 1 second to 24 hours"
        );
        for key in &self.route {
            let [east, altitude, south, yaw, pitch] = key.pose;
            ensure!(
                east.abs() < 29_990_000.
                    && south.abs() < 29_990_000.
                    && altitude.abs() < 2048.
                    && yaw.abs() <= 36000.
                    && pitch.abs() <= 90.,
                "Invalid pose at {} ms",
                key.at_ms
            );
        }
        ensure!(
            self.actions.len() <= 4096
                && self
                    .actions
                    .windows(2)
                    .all(|pair| pair[0].tick <= pair[1].tick)
                && self
                    .actions
                    .iter()
                    .all(|action| action.tick < period.div_ceil(50)),
            "Actions must be in tick order within the route"
        );
        ensure!(
            self.captures.len() <= 64
                && self
                    .captures
                    .windows(2)
                    .all(|pair| pair[0].at_ms < pair[1].at_ms)
                && self
                    .captures
                    .iter()
                    .all(|capture| capture.at_ms < period && identifier(&capture.label)),
            "Invalid or unordered capture markers"
        );
        ensure!(
            self.requires.iter().all(|item| match item.as_str() {
                "terrain" => self.fixture != Fixture::Frontier,
                "meshes" => true,
                "lod" => self.fixture == Fixture::Terrain && self.margin <= 32 && period <= 300_000,
                "productive" => self.fixture == Fixture::Factory,
                "destination" => self.fixture == Fixture::Crossing,
                "portalViews" => matches!(self.fixture, Fixture::Mirrors | Fixture::Crossing),
                _ => false,
            }) && self
                .assertions
                .iter()
                .all(|(name, minimum)| identifier(name) && *minimum > 0),
            "Invalid readiness or assertion"
        );
        ensure!(
            self.fixture != Fixture::Frontier || matches!(self.reset, Reset::FreshWorld),
            "Frontier runs require a fresh world"
        );
        let expected = match self.fixture {
            Fixture::Factory | Fixture::Crossing => Some("minecraft:overworld"),
            Fixture::Mirrors => Some("minecraft:the_nether"),
            _ => None,
        };
        ensure!(
            expected.is_none_or(|dimension| dimension == self.dimension),
            "Fixture and dimension do not match"
        );
        Ok(())
    }
}

impl Take {
    pub fn validate(&self, headless: bool) -> Result<()> {
        if let Some(suite) = &self.suite {
            ensure!(
                identifier(&suite.id) && suite.revision > 0,
                "Invalid suite revision"
            );
        }
        self.scene
            .validate()
            .with_context(|| format!("Invalid scene {}", self.scene.id))?;
        ensure!(
            (1000..=86400000).contains(&self.duration_ms),
            "Duration must be 1 to 86400 seconds"
        );
        ensure!(
            !headless || self.scene.fixture == Fixture::Factory,
            "{} requires a rendering client",
            self.scene.id
        );
        ensure!(
            self.scene.looping
                || self.duration_ms <= self.scene.route.last().context("Empty route")?.at_ms,
            "{} is not loopable; clip to the route length",
            self.scene.id
        );
        let period = self.scene.route.last().context("Missing route")?.at_ms;
        ensure!(
            self.duration_ms.div_ceil(period) * self.scene.actions.len() as u64 <= 100_000,
            "Too many scripted actions; split the run"
        );
        Ok(())
    }
}

pub struct Catalog {
    pub scenes: BTreeMap<String, Scene>,
    pub suites: BTreeMap<String, Suite>,
}

fn load<T: serde::de::DeserializeOwned>(root: &Path, folder: &str) -> Result<BTreeMap<String, T>> {
    let dir = storage::safe_join(root, folder)?;
    let mut records = BTreeMap::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("Read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        ensure!(
            entry.file_type()?.is_file() && entry.metadata()?.len() <= 4_194_304,
            "Expected regular recipe under 4 MiB"
        );
        let id = path
            .file_stem()
            .and_then(|name| name.to_str())
            .context("Invalid recipe filename")?;
        records.insert(
            id.to_owned(),
            storage::read_json(&path).with_context(|| format!("Read recipe {id}"))?,
        );
    }
    Ok(records)
}

impl Catalog {
    pub fn read(root: &Path) -> Result<Self> {
        let catalog = Self {
            scenes: load(root, "scenes")?,
            suites: load(root, "suites")?,
        };
        for (id, scene) in &catalog.scenes {
            ensure!(id == &scene.id, "Scene filename {id} does not match id");
            scene
                .validate()
                .with_context(|| format!("Invalid recipe {id}"))?;
        }
        for (id, suite) in &catalog.suites {
            ensure!(
                suite.schema == 1
                    && suite.revision > 0
                    && identifier(id)
                    && id == &suite.id
                    && !catalog.scenes.contains_key(id),
                "Invalid suite {id}"
            );
            ensure!(
                (1..=64).contains(&suite.scenes.len())
                    && suite
                        .scenes
                        .iter()
                        .all(|part| !catalog.suites.contains_key(part)),
                "Suites must contain 1–64 standalone scenes"
            );
            catalog.resolve(&suite.scenes, false)?;
        }
        Ok(catalog)
    }

    pub fn resolve(&self, selected: &[String], headless: bool) -> Result<Vec<Take>> {
        let mut takes = Vec::new();
        for selection in selected {
            let parts = self
                .suites
                .get(selection)
                .map_or(std::slice::from_ref(selection), |suite| {
                    suite.scenes.as_slice()
                });
            for part in parts {
                let (name, length) = part
                    .split_once(':')
                    .map_or((part.as_str(), None), |(id, time)| (id, Some(time)));
                let scene = self
                    .scenes
                    .get(name)
                    .with_context(|| format!("Unknown scene {name}; use bench list"))?
                    .clone();
                let seconds = match length {
                    None => scene.seconds,
                    Some(duration) => duration
                        .strip_suffix('s')
                        .context("Use a duration like :120s")?
                        .parse()?,
                };
                let take = Take {
                    scene,
                    suite: self.suites.get(selection).map(|suite| SuiteRevision {
                        id: suite.id.clone(),
                        revision: suite.revision,
                    }),
                    duration_ms: seconds.checked_mul(1000).context("Duration overflow")?,
                };
                takes.push(take);
                ensure!(takes.len() <= 64, "At most 64 scenes per run");
            }
        }
        validate(&takes, headless)?;
        Ok(takes)
    }
}

pub(super) fn validate(takes: &[Take], headless: bool) -> Result<()> {
    ensure!((1..=64).contains(&takes.len()), "Expected 1–64 scenes");
    for take in takes {
        take.validate(headless)?;
        ensure!(take.scene.seed == takes[0].scene.seed, "Mixed world seeds");
        ensure!(
            takes.len() == 1 || matches!(take.scene.reset, Reset::Rebuild),
            "Fresh-world scenes run alone"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn recipe() -> serde_json::Value {
        json!({"schema":1,"id":"flight","revision":1,"title":"Route","fixture":"terrain",
            "seed":17,"dimension":"minecraft:overworld","seconds":4,"warmMs":1000,"sampleMs":250,
            "margin":4,"time":6000,"weather":"clear","reset":"rebuild","looping":false,
            "route":[{"atMs":0,"pose":[0,70,0,0,0],"ease":"linear"},{"atMs":4000,"pose":[4,72,0,360,0],"ease":"smooth"}],
            "actions":[{"tick":4,"kind":"swing"}],"captures":[{"atMs":3000,"label":"first"}],
            "requires":["terrain","meshes"],"assertions":{"moving":1}})
    }

    #[test]
    fn rejects_executable_actions_invalid_timing_and_unmet_dependencies() -> Result<()> {
        let mut data = recipe();
        data["actions"][0]["kind"] = json!("command");
        assert!(serde_json::from_value::<Scene>(data).is_err());
        for (key, value) in [
            ("/requires/0", json!("productive")),
            ("/actions/0/tick", json!(80)),
            ("/route/1/atMs", json!(0)),
            ("/route/0/pose/4", json!(91)),
            ("/captures/0/label", json!("../x")),
        ] {
            let mut invalid = recipe();
            *invalid.pointer_mut(key).unwrap() = value;
            assert!(serde_json::from_value::<Scene>(invalid)?
                .validate()
                .is_err());
        }
        Ok(())
    }

    #[test]
    fn playlists_resolve_exact_fixed_speed_routes_and_reject_mismatched_modes() -> Result<()> {
        let root = tempfile::tempdir()?;
        for kind in ["scenes", "suites"] {
            fs::create_dir(root.path().join(kind))?;
        }
        storage::write_json(&root.path().join("scenes/flight.json"), &recipe())?;
        storage::write_json(
            &root.path().join("suites/trial.json"),
            &json!({"schema":1,"id":"trial","revision":1,"scenes":["flight:2s","flight"]}),
        )?;
        let catalog = Catalog::read(root.path())?;
        let takes = catalog.resolve(&["trial".into()], false)?;
        assert_eq!(takes[0].suite.as_ref().unwrap().revision, 1);
        assert!(catalog.resolve(&["flight".into()], false)?[0]
            .suite
            .is_none());
        assert_eq!(takes[0].duration_ms, 2000);
        assert_eq!(takes[1].duration_ms, 4000);
        assert_eq!(takes[0].scene.route[1].at_ms, 4000);
        assert!(catalog.resolve(&["flight:5s".into()], false).is_err());
        assert!(catalog.resolve(&["flight".into()], true).is_err());
        Ok(())
    }
}
