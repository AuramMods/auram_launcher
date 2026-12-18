use super::*;
use crate::{
    download::{Checksum, Downloader},
    storage::Layout,
};
use axum::{
    extract::{OriginalUri, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Router,
};
use serde_json::{json, Value};
use sha1::Digest;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Responses {
    bodies: BTreeMap<String, Vec<u8>>,
    limited: BTreeSet<String>,
    requests: Vec<String>,
    delay: std::time::Duration,
}
struct Fixture {
    state: Arc<Mutex<Responses>>,
    server: tokio::task::JoinHandle<()>,
    packs: Packs,
    _temp: tempfile::TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(sha1::Sha1::digest(bytes))
}
fn blob(bytes: &[u8]) -> String {
    let mut h = sha1::Sha1::new();
    h.update(format!("blob {}\0", bytes.len()));
    h.update(bytes);
    hex::encode(h.finalize())
}
type Files = BTreeMap<String, Vec<u8>>;
fn files(entries: &[(&str, &str)]) -> Files {
    let mut result = Files::from([
        ("mmc-pack.json".into(), b"{}".to_vec()),
        (".packignore".into(), b"minecraft/ignored\n".to_vec()),
    ]);
    result.extend(
        entries
            .iter()
            .map(|(p, b)| (p.to_string(), b.as_bytes().to_vec())),
    );
    result
}
impl Fixture {
    async fn new() -> Self {
        let state = Arc::new(Mutex::new(Responses::default()));
        async fn serve(
            State(state): State<Arc<Mutex<Responses>>>,
            OriginalUri(uri): OriginalUri,
        ) -> impl IntoResponse {
            let (status, body, delay) = {
                let mut state = state.lock().unwrap();
                let path = uri.path_and_query().unwrap().as_str().to_string();
                state.requests.push(path.clone());
                let (status, body) = if state.limited.contains(&path) {
                    (StatusCode::TOO_MANY_REQUESTS, b"rate limited".to_vec())
                } else {
                    match state.bodies.get(&path) {
                        Some(body) => (StatusCode::OK, body.clone()),
                        None => (StatusCode::NOT_FOUND, Vec::new()),
                    }
                };
                (status, body, state.delay)
            };
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            (status, [("retry-after", "0")], body)
        }
        let router = Router::new().fallback(get(serve)).with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let temp = tempfile::tempdir().unwrap();
        let layout = Layout::new(temp.path().to_owned()).unwrap();
        let mut packs = Packs::new(layout.clone(), Downloader::new(&layout).unwrap());
        packs.repository = Repository {
            api: format!("http://{addr}/api"),
            raw: format!("http://{addr}/raw/"),
            distribution: None,
            ..Repository::default()
        };
        Self {
            state,
            server,
            packs,
            _temp: temp,
        }
    }
    fn response(&self, path: &str, value: Value) {
        self.state
            .lock()
            .unwrap()
            .bodies
            .insert(path.into(), serde_json::to_vec(&value).unwrap());
    }
    fn snapshot(
        &self,
        name: &str,
        entries: Files,
        previous: Option<&PackTag>,
        changes: Option<Vec<String>>,
    ) -> PackTag {
        let sha = hash(name.as_bytes());
        let content = hash(format!("content-{name}").as_bytes());
        let mut entries = entries;
        if let Some(changes) = changes {
            let n = name.parse::<u64>().unwrap();
            // Exercise metadata path indirection; do not hard-code changelist/<build>.json.
            let path = format!("changelist/build {name}.json");
            entries.insert(
                "auram.json".into(),
                serde_json::to_vec(&json!({"version":n,"changelist":path,"extra":"retained"}))
                    .unwrap(),
            );
            entries.insert(path.clone(),serde_json::to_vec(&json!({"schema":1,"version":n,"previousVersion":previous.map(|p|&p.name),"previousCommit":previous.map(|p|&p.sha),"contentCommit":content,"changes":changes})).unwrap());
        }
        fn tree(f: &Fixture, files: &Files) -> String {
            let mut groups = BTreeMap::<String, Files>::new();
            let mut direct = Vec::new();
            let mut recursive = Vec::new();
            for (path, bytes) in files {
                recursive.push(json!({"path":path,"sha":blob(bytes),"type":"blob","mode":"100644","size":bytes.len()}));
                if let Some((folder, rest)) = path.split_once('/') {
                    groups
                        .entry(folder.into())
                        .or_default()
                        .insert(rest.into(), bytes.clone());
                } else {
                    direct.push(json!({"path":path,"sha":blob(bytes),"type":"blob","mode":"100644","size":bytes.len()}));
                }
            }
            for (folder, files) in groups {
                let sha = tree(f, &files);
                direct.push(
                    json!({"path":folder,"sha":sha,"type":"tree","mode":"040000","size":null}),
                );
            }
            let sha = hash(&serde_json::to_vec(&direct).unwrap());
            f.response(
                &format!("/api/git/trees/{sha}"),
                json!({"tree":direct,"truncated":false}),
            );
            f.response(
                &format!("/api/git/trees/{sha}?recursive=1"),
                json!({"tree":recursive,"truncated":false}),
            );
            sha
        }
        let root = tree(self, &entries);
        let root_body =
            self.state.lock().unwrap().bodies[&format!("/api/git/trees/{root}")].clone();
        self.state
            .lock()
            .unwrap()
            .bodies
            .insert(format!("/api/git/trees/{sha}"), root_body);
        for (path, bytes) in &entries {
            let url = self.packs.repository.raw_url(&sha, path).unwrap();
            self.state
                .lock()
                .unwrap()
                .bodies
                .insert(url.path().into(), bytes.clone());
        }
        let tag_object = hash(format!("annotated-{name}").as_bytes());
        self.response(
            &format!("/api/git/ref/tags/{name}"),
            json!({"object":{"type":"tag","sha":tag_object}}),
        );
        self.response(
            &format!("/api/git/tags/{tag_object}"),
            json!({"object":{"type":"commit","sha":sha}}),
        );
        self.response(
            &format!("/api/git/commits/{sha}"),
            json!({"parents":[{"sha":content}]}),
        );
        PackTag {
            name: name.into(),
            sha,
        }
    }
    fn latest(&self, tag: &PackTag) {
        let bytes =
            self.state.lock().unwrap().bodies[&format!("/raw/{}/auram.json", tag.sha)].clone();
        self.state
            .lock()
            .unwrap()
            .bodies
            .insert("/raw/main/auram.json".into(), bytes);
    }
    fn clear_requests(&self) {
        self.state.lock().unwrap().requests.clear();
    }
    fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }
    fn payloads(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .filter(|p| p.starts_with("/raw/") && p.contains("/minecraft/"))
            .collect()
    }
    async fn install(&self, tag: &PackTag) -> Manifest {
        let source = self.packs.source();
        let selection = source.selection(tag, &Job::default()).await.unwrap();
        let manifest = source
            .inventory(tag.clone(), &selection, &Job::default())
            .await
            .unwrap();
        storage::write_json(&source.snapshot(&tag.sha), &manifest).unwrap();
        self.packs
            .reconcile(
                &self.packs.layout.client(),
                &self.packs.layout.state("tx"),
                None,
                &manifest,
                &Job::default(),
                false,
            )
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn updates_verify_tracked_sources_and_configs_without_rechecking_every_launch() {
    let fixture = Fixture::new().await;
    let shader = "minecraft/shaderpacks/legacy/Other/shaders/lib/light.glsl";
    let archive = "minecraft/shaderpacks/Bundled.zip";
    let config = "minecraft/config/pack-rules.toml";
    let template = "minecraft/defaultconfigs/pack.toml";
    let jar = "minecraft/mods/unchanged.jar";
    let files = files(&[
        (shader, "source"),
        (archive, "archive"),
        (config, "config"),
        (template, "template"),
        (jar, "jar"),
    ]);
    let base = fixture.snapshot("20", files.clone(), None, Some(vec![]));
    fixture.install(&base).await;
    let client = fixture.packs.layout.client();
    let job = Job::default();
    for path in [shader, config, jar] {
        storage::atomic_write(&client.join(path), b"stale").unwrap();
    }
    for path in [archive, template] {
        fs::remove_file(client.join(path)).unwrap();
    }
    let target = fixture.snapshot("21", files, Some(&base), Some(vec![]));
    fixture.latest(&target);
    fixture.packs.update(false, &job).await.unwrap();
    for (path, expected) in [
        (shader, "source"),
        (archive, "archive"),
        (config, "config"),
        (template, "template"),
        (jar, "stale"),
    ] {
        assert_eq!(
            fs::read_to_string(client.join(path)).unwrap(),
            expected,
            "{path}"
        );
    }
    storage::atomic_write(&client.join(shader), b"local").unwrap();
    fixture.packs.update(false, &job).await.unwrap();
    assert_eq!(fs::read(client.join(shader)).unwrap(), b"local");
    fixture.packs.update(true, &job).await.unwrap();
    assert_eq!(fs::read(client.join(shader)).unwrap(), b"source");
    assert_eq!(fs::read(client.join(jar)).unwrap(), b"jar");
}

#[tokio::test]
async fn shader_updates_keep_local_selection_and_unowned_archives() {
    let fixture = Fixture::new().await;
    let oculus = "minecraft/config/oculus.properties";
    let archive = "minecraft/shaderpacks/Custom.zip";
    let base = fixture.snapshot(
        "24",
        files(&[(oculus, "shaderPack=Old\nenableShaders=true\nquality=1\n")]),
        None,
        Some(vec![]),
    );
    fixture.install(&base).await;
    let root = fixture.packs.layout.client();
    storage::atomic_write(&root.join(archive), b"custom pack").unwrap();
    storage::atomic_write(
        &root.join(oculus),
        b"shaderPack=Custom.zip\nenableShaders=false\nquality=1\n",
    )
    .unwrap();
    let target = fixture.snapshot(
        "25",
        files(&[
            (oculus, "shaderPack=New\nenableShaders=true\nquality=2\n"),
            (archive, "bundled pack"),
        ]),
        Some(&base),
        Some(vec![format!("*{oculus}"), format!("+{archive}")]),
    );
    fixture.latest(&target);
    for repair in [false, true] {
        let installed = fixture.packs.update(repair, &Job::default()).await.unwrap();
        assert_eq!(
            fs::read(root.join(oculus)).unwrap(),
            b"shaderPack=Custom.zip\nenableShaders=false\nquality=2\n"
        );
        assert_eq!(fs::read(root.join(archive)).unwrap(), b"custom pack");
        assert!(!installed.files.contains_key(archive));
    }
}

#[tokio::test]
async fn settings_merge_shipped_changes_and_carry_player_edits_across_releases() {
    let fixture = Fixture::new().await;
    let options = "minecraft/options.txt";
    let preset = "minecraft/shaderpacks/legacy/Other.txt";
    let source = "minecraft/shaderpacks/legacy/Other/shaders/light.glsl";
    let jei = "minecraft/config/jei/jei-client.ini";
    let embeddium = "minecraft/config/embeddium-options.json";
    let base = fixture.snapshot(
        "31",
        files(&[
            (options, "key:old\nchat:true\nremoved:0\n"),
            (preset, "BLOOM=1\nFOG=2\n"),
            (source, "old"),
            (jei, "[search]\nShow = false\n"),
            (embeddium, r#"{"quality":{"fog":true,"limit":4}}"#),
        ]),
        None,
        Some(vec![]),
    );
    fixture.install(&base).await;
    let client = fixture.packs.layout.client();
    for (path, local) in [
        (
            options,
            "key:custom:binding\nchat:true\nremoved:0\nplayer:extra\n",
        ),
        (preset, "BLOOM=9\nFOG=2\n"),
        (embeddium, r#"{"quality":{"fog":false,"limit":4}}"#),
    ] {
        storage::atomic_write(&client.join(path), local.as_bytes()).unwrap();
    }
    let target = fixture.snapshot(
        "32",
        files(&[
            (options, "key:new\nchat:false\nadded:1\n"),
            (preset, "BLOOM=3\nFOG=4\n"),
            (source, "new"),
            (jei, "[search]\nShow = true\n"),
            (embeddium, r#"{"quality":{"fog":true,"limit":8}}"#),
        ]),
        Some(&base),
        Some(
            [options, preset, source, jei, embeddium]
                .map(|path| format!("*{path}"))
                .to_vec(),
        ),
    );
    fixture.latest(&target);
    let job = Job::default();
    for repair in [false, false, true] {
        let installed = fixture.packs.update(repair, &job).await.unwrap();
        assert_eq!(installed.files[preset].sha, blob(b"BLOOM=3\nFOG=4\n"));
        assert_eq!(
            fs::read(fixture.packs.blob_path(&installed.files[preset])).unwrap(),
            b"BLOOM=3\nFOG=4\n"
        );
        assert_eq!(fs::read(client.join(preset)).unwrap(), b"BLOOM=9\nFOG=4\n");
        assert_eq!(
            fs::read(client.join(jei)).unwrap(),
            b"[search]\nShow = true\n"
        );
        let actual: serde_json::Value = storage::read_json(&client.join(embeddium)).unwrap();
        assert_eq!(actual, json!({"quality":{"fog":false,"limit":8}}));
        let text = fs::read_to_string(client.join(options)).unwrap();
        assert_eq!(
            text.lines().collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "key:custom:binding",
                "chat:false",
                "player:extra",
                "added:1"
            ])
        );
    }
    let next = fixture.snapshot(
        "33",
        files(&[(preset, "BLOOM=5\nFOG=6\n"), (source, "new")]),
        Some(&target),
        Some(vec![format!("*{preset}")]),
    );
    fixture.latest(&next);
    fixture.packs.update(false, &job).await.unwrap();
    assert_eq!(fs::read(client.join(preset)).unwrap(), b"BLOOM=9\nFOG=6\n");
}

#[tokio::test]
async fn aurambliss_updates_shader_sources_together_and_preserves_user_files() {
    let fixture = Fixture::new().await;
    let params = "minecraft/shaderpacks/AuramBliss/shaders/lib/Shadow_Params.glsl";
    let patch = "minecraft/shaderpacks/AuramBliss/shaders/world0/voxy_shadow.glsl";
    let obsolete = "minecraft/shaderpacks/AuramBliss/shaders/obsolete.glsl";
    let settings = "minecraft/shaderpacks/AuramBliss.txt";
    let custom = "minecraft/shaderpacks/Custom/shaders/lib/Shadow_Params.glsl";
    let base = fixture.snapshot(
        "479",
        files(&[(params, "old"), (obsolete, "old"), (settings, "defaults")]),
        None,
        Some(vec![]),
    );
    let previous = fixture.install(&base).await;
    let client = fixture.packs.layout.client();
    storage::atomic_write(&client.join(settings), b"my options").unwrap();
    storage::atomic_write(&client.join(custom), b"my shader").unwrap();
    let target = fixture.snapshot(
        "550",
        files(&[
            (params, "helper"),
            (patch, "caller"),
            (settings, "new defaults"),
        ]),
        Some(&base),
        Some(vec![
            format!("*{params}"),
            format!("+{patch}"),
            format!("-{obsolete}"),
            format!("*{settings}"),
        ]),
    );
    fixture.latest(&target);
    let job = Job::default();
    let mut installed = fixture.packs.update(false, &job).await.unwrap();
    assert_eq!(fs::read(client.join(patch)).unwrap(), b"caller");
    assert_eq!(fs::read(client.join(params)).unwrap(), b"helper");
    assert!(!client.join(obsolete).exists());

    installed
        .files
        .insert(params.into(), previous.files[params].clone());
    storage::write_json(&client.join(".auram-manifest.json"), &installed).unwrap();
    storage::atomic_write(&client.join(params), b"old").unwrap();
    let healed = fixture.packs.update(false, &job).await.unwrap();
    assert_eq!(healed.files[params].sha, blob(b"helper"));
    assert_eq!(fs::read(client.join(params)).unwrap(), b"helper");

    storage::atomic_write(&client.join(params), b"edited").unwrap();
    fixture.packs.update(true, &job).await.unwrap();
    assert_eq!(fs::read(client.join(params)).unwrap(), b"helper");
    assert!(
        walkdir::WalkDir::new(fixture.packs.layout.root.join("backups"))
            .into_iter()
            .filter_map(Result::ok)
            .any(|entry| entry.path().ends_with(params)
                && fs::read(entry.path()).unwrap() == b"edited")
    );
    assert_eq!(fs::read(client.join(settings)).unwrap(), b"my options");
    assert_eq!(fs::read(client.join(custom)).unwrap(), b"my shader");
}

#[tokio::test]
async fn exact_release_switch_restores_pack_files_and_keeps_the_pin_at_startup() {
    let f = Fixture::new().await;
    let old = f.snapshot(
        "145",
        files(&[
            ("minecraft/mods/old.jar", "old jar"),
            ("minecraft/config/rules.toml", "old config"),
            ("minecraft/shaderpacks/old.zip", "old shader"),
            ("minecraft/scripts/rules.zs", "old script"),
            ("minecraft/kubejs/server_scripts/rules.js", "old KubeJS"),
        ]),
        None,
        None,
    );
    let new = f.snapshot(
        "173",
        files(&[
            ("minecraft/mods/new.jar", "new jar"),
            ("minecraft/config/rules.toml", "new config"),
            ("minecraft/shaderpacks/new.zip", "new shader"),
            ("minecraft/scripts/rules.zs", "new script"),
            ("minecraft/kubejs/server_scripts/rules.js", "new KubeJS"),
        ]),
        None,
        None,
    );
    f.install(&new).await;
    let client = f.packs.layout.client();
    storage::atomic_write(
        &client.join("minecraft/config/rules.toml"),
        b"local config edit",
    )
    .unwrap();
    storage::atomic_write(
        &client.join("minecraft/shaderpacks/custom.zip"),
        b"custom shader",
    )
    .unwrap();
    storage::atomic_write(&client.join("minecraft/saves/world/level.dat"), b"world").unwrap();
    f.clear_requests();
    let job = Job::default();
    let selected = f.packs.release(Some("145"), &job).await.unwrap();
    assert_eq!(selected, old);
    f.packs.switch_release(selected, &job).await.unwrap();
    for (file, content) in [
        ("mods/old.jar", "old jar"),
        ("config/rules.toml", "old config"),
        ("shaderpacks/old.zip", "old shader"),
        ("shaderpacks/custom.zip", "custom shader"),
        ("scripts/rules.zs", "old script"),
        ("kubejs/server_scripts/rules.js", "old KubeJS"),
        ("saves/world/level.dat", "world"),
    ] {
        assert_eq!(
            std::fs::read_to_string(client.join("minecraft").join(file)).unwrap(),
            content
        );
    }
    for path in ["mods/new.jar", "shaderpacks/new.zip"] {
        assert!(!client.join("minecraft").join(path).exists());
    }
    assert!(walkdir::WalkDir::new(f.packs.layout.root.join("backups"))
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .any(|entry| std::fs::read(entry.path()).unwrap() == b"local config edit"));
    assert!(f.payloads().iter().all(|path| path.contains(&old.sha)));
    f.clear_requests();
    let startup = f.packs.prepare_pinned(&old, &job).await.unwrap();
    assert_eq!(startup.version.as_deref(), Some("145"));
    assert!(f.requests().is_empty());
    f.packs.switch_release(new.clone(), &job).await.unwrap();
    assert_eq!(f.packs.installed().unwrap().unwrap().tag, new);
    assert!(
        f.payloads().is_empty(),
        "Verified pack bytes should be reused"
    );
}

#[tokio::test]
async fn selector_lists_legacy_tags_in_order_and_reuses_the_cached_list() {
    let f = Fixture::new().await;
    f.response(
        "/api/tags?per_page=100&page=1",
        json!([
            {"name":"9"}, {"name":"173"}, {"name":"1.0.7"}, {"name":"19"}, {"name":"notes"}
        ]),
    );
    let job = Job::default();
    let expected = vec!["173", "19", "9", "1.0.7"];
    assert_eq!(f.packs.release_names(&job).await.unwrap(), expected);
    f.state.lock().unwrap().bodies.clear();
    assert_eq!(f.packs.release_names(&job).await.unwrap(), expected);
}

// Stage the same versioned source and immutable objects produced by a real
// server build, without needing Java/Forge in a deterministic transport test.
async fn stage_server(f: &Fixture, tag: &PackTag) {
    let client = f.install(tag).await;
    let payload = Manifest {
        files: client
            .files
            .into_iter()
            .filter_map(|(path, mut file)| {
                let destination = path.strip_prefix("minecraft/")?;
                if !crate::deploy::payload_path(destination) {
                    return None;
                }
                file.source = Some(path.clone());
                Some((destination.to_string(), file))
            })
            .collect(),
        ..client
    };
    storage::write_json(
        &f.packs.layout.state("server-deploy-payload.json"),
        &payload,
    )
    .unwrap();
    let version = crate::server::ServerVersion {
        schema: 1,
        version: tag.name.clone(),
        commit: tag.sha.clone(),
        minecraft: "1.20.1".into(),
        forge: "47.4.10".into(),
    };
    storage::write_json(&f.packs.layout.server().join("auram.json"), &version).unwrap();
    let mut runtime = payload.clone();
    for (path, bytes) in [
        ("run.sh", b"#!/bin/sh\n# verified fixture\n".as_slice()),
        ("libraries/forge.jar", b"runtime"),
        ("user_jvm_args.txt", b"-Xmx4096M"),
        ("server.properties", b"default properties"),
    ] {
        let file = PackFile {
            sha: blob(bytes),
            size: bytes.len() as u64,
            mode: "100644".into(),
            source: None,
        };
        storage::atomic_write(&f.packs.blob_path(&file), bytes).unwrap();
        runtime.files.insert(path.into(), file);
    }
    storage::write_json(
        &f.packs.layout.server().join(".auram-manifest.json"),
        &runtime,
    )
    .unwrap();
}

#[tokio::test]
async fn saved_local_servers_use_real_transactions_and_changelists_independently() {
    use crate::{
        deploy::{self, connection::Remote},
        server_instances,
    };
    let f = Fixture::new().await;
    let a = f._temp.path().join("Server 世界 A");
    let b = f._temp.path().join("Server B");
    // Destinations are external to the launcher's data tree, as a user-selected
    // server directory is in production.
    let external = tempfile::tempdir().unwrap();
    let a = external.path().join(a.file_name().unwrap());
    let b = external.path().join(b.file_name().unwrap());
    for directory in [&a, &b] {
        fs::create_dir(directory).unwrap();
        storage::atomic_write(&directory.join("world/level.dat"), b"world").unwrap();
        storage::atomic_write(&directory.join("server.properties"), b"private properties").unwrap();
        storage::atomic_write(&directory.join("mods/custom.jar"), b"old custom mod").unwrap();
        storage::atomic_write(&directory.join("config/custom.toml"), b"old custom config").unwrap();
    }
    storage::atomic_write(&a.join("mods/client.jar.client"), b"same").unwrap();
    let base = f.snapshot(
        "139",
        files(&[
            ("server_config.conf", ""),
            ("minecraft/mods/client.jar", "same"),
            ("minecraft/mods/obsolete.jar", "old"),
            ("minecraft/config/stable.toml", "stable"),
            ("minecraft/config/changed.toml", "before"),
        ]),
        None,
        Some(vec![]),
    );
    stage_server(&f, &base).await;
    let first = server_instances::deploy_local(&f.packs, &a.to_string_lossy(), &Job::default())
        .await
        .unwrap();
    assert_eq!(first.version, "139");
    assert!(!a.join("mods/client.jar").exists());
    assert_eq!(fs::read(a.join("mods/client.jar.client")).unwrap(), b"same");
    assert!(!a.join("mods/custom.jar").exists());
    assert!(!a.join("config/custom.toml").exists());
    assert_eq!(fs::read(a.join("world/level.dat")).unwrap(), b"world");
    assert_eq!(
        fs::read(a.join("server.properties")).unwrap(),
        b"private properties"
    );
    assert_eq!(fs::read(a.join("libraries/forge.jar")).unwrap(), b"runtime");
    storage::atomic_write(&a.join("config/stable.toml"), b"user change").unwrap();
    storage::atomic_write(&a.join("user_jvm_args.txt"), b"-Xmx6000M").unwrap();
    let target = f.snapshot(
        "145",
        files(&[
            ("server_config.conf", ""),
            ("minecraft/mods/renamed.jar", "same"),
            ("minecraft/config/stable.toml", "stable"),
            ("minecraft/config/changed.toml", "after"),
            ("minecraft/kubejs/server_scripts/new.js", "script"),
        ]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/client.jar".into(),
            "-minecraft/mods/obsolete.jar".into(),
            "+minecraft/mods/renamed.jar".into(),
            "*minecraft/config/changed.toml".into(),
            "+minecraft/kubejs/server_scripts/new.js".into(),
        ]),
    );
    stage_server(&f, &target).await;
    // A cancelled deployment must leave the actual known server version intact.
    let cancelled = Job::default();
    cancelled.cancel.cancel();
    assert!(
        server_instances::deploy_local(&f.packs, &a.to_string_lossy(), &cancelled)
            .await
            .is_err()
    );
    let remote = deploy::local::LocalRemote::new(a.clone()).unwrap();
    assert_eq!(
        deploy::read_version(&remote)
            .await
            .unwrap()
            .unwrap()
            .version,
        "139"
    );
    let planned = deploy::inspect(&f.packs, &remote, &Job::default())
        .await
        .unwrap();
    assert_eq!(planned.strategy, "changelists", "{:?}", planned.notes);
    let updated = server_instances::deploy_local(&f.packs, &a.to_string_lossy(), &Job::default())
        .await
        .unwrap();
    assert_eq!(updated.version, "145");
    assert_eq!(
        fs::read(a.join("mods/renamed.jar.client")).unwrap(),
        b"same"
    );
    assert!(!a.join("mods/client.jar.client").exists());
    assert!(!a.join("mods/obsolete.jar").exists());
    assert_eq!(
        fs::read(a.join("config/stable.toml")).unwrap(),
        b"user change"
    );
    assert_eq!(fs::read(a.join("config/changed.toml")).unwrap(), b"after");
    assert_eq!(fs::read(a.join("user_jvm_args.txt")).unwrap(), b"-Xmx6000M");
    assert!(remote.stat(".auram-deploy/lock").await.unwrap().is_none());
    let full = server_instances::deploy_local(&f.packs, &b.to_string_lossy(), &Job::default())
        .await
        .unwrap();
    assert_eq!(full.version, "145");
    assert_eq!(fs::read(b.join("mods/renamed.jar")).unwrap(), b"same");
    for directory in [&a, &b] {
        assert_eq!(
            fs::read(directory.join("world/level.dat")).unwrap(),
            b"world"
        );
        assert_eq!(
            fs::read(directory.join("server.properties")).unwrap(),
            b"private properties"
        );
        assert!(
            walkdir::WalkDir::new(directory.join(".auram-deploy/transactions"))
                .into_iter()
                .filter_map(|e| e.ok())
                .any(|e| e.file_name() == "custom.jar")
        );
    }
}

#[tokio::test]
async fn force_reinstall_deletes_all_client_data_and_reuses_verified_shared_content() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[
            ("minecraft/mods/shared.jar", "shared"),
            ("minecraft/mods/old.jar", "old"),
            ("minecraft/config/a.toml", "old config"),
        ]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    for path in [
        "saves/world/level.dat",
        "screenshots/screenshot.png",
        "options.txt",
        "resourcepacks/custom.zip",
        "shaderpacks/custom.zip",
        "mods/custom.jar",
    ] {
        storage::atomic_write(&f.packs.layout.game().join(path), b"user file").unwrap();
    }
    // A broken installed-manifest file must not prevent an explicit reset.
    storage::atomic_write(
        &f.packs.layout.client().join(".auram-manifest.json"),
        b"invalid state",
    )
    .unwrap();
    let retained = [
        f.packs.layout.runtime().join("assets/objects/retained"),
        f.packs.layout.server().join("world/level.dat"),
        f.packs.layout.state("settings.json"),
        f.packs.layout.root.join("downloads/retained.part"),
    ];
    for path in &retained {
        storage::atomic_write(path, b"retained").unwrap();
    }
    let target = f.snapshot(
        "145",
        files(&[
            ("minecraft/mods/shared.jar", "shared"),
            ("minecraft/mods/new.jar", "new"),
            ("minecraft/config/a.toml", "fresh config"),
        ]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/old.jar".into(),
            "+minecraft/mods/new.jar".into(),
            "*minecraft/config/a.toml".into(),
        ]),
    );
    f.latest(&target);
    f.clear_requests();
    let installed = f.packs.force_reinstall(&Job::default()).await.unwrap();
    assert_eq!(installed.tag.sha, target.sha);
    assert_eq!(
        fs::read(f.packs.layout.game().join("mods/new.jar")).unwrap(),
        b"new"
    );
    assert_eq!(
        fs::read(f.packs.layout.game().join("config/a.toml")).unwrap(),
        b"fresh config"
    );
    for path in [
        "saves",
        "screenshots",
        "options.txt",
        "resourcepacks",
        "shaderpacks",
        "mods/custom.jar",
        "mods/old.jar",
    ] {
        assert!(
            !f.packs.layout.game().join(path).exists(),
            "{path} survived the reset"
        );
    }
    for path in retained {
        assert_eq!(fs::read(path).unwrap(), b"retained");
    }
    assert!(
        f.payloads().iter().all(|p| !p.ends_with("shared.jar")),
        "Unchanged cached jar was fetched again"
    );
    assert!(!f.packs.layout.client_reset_pending().unwrap());
}

#[tokio::test]
async fn failed_force_reinstall_leaves_no_old_install_pointer_and_can_retry_fresh() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/old.jar", "old")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    storage::atomic_write(
        &f.packs.layout.game().join("saves/world/level.dat"),
        b"world",
    )
    .unwrap();
    let target = f.snapshot(
        "145",
        files(&[("minecraft/mods/new.jar", "new")]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/old.jar".into(),
            "+minecraft/mods/new.jar".into(),
        ]),
    );
    f.latest(&target);
    let path = format!("/raw/{}/minecraft/mods/new.jar", target.sha);
    let body = f.state.lock().unwrap().bodies.remove(&path).unwrap();
    assert!(f.packs.force_reinstall(&Job::default()).await.is_err());
    assert!(f.packs.installed().unwrap().is_none());
    assert!(!f.packs.layout.game().join("saves/world/level.dat").exists());
    f.state.lock().unwrap().bodies.insert(path, body);
    assert_eq!(
        f.packs
            .update(false, &Job::default())
            .await
            .unwrap()
            .tag
            .sha,
        target.sha
    );
    assert_eq!(
        fs::read(f.packs.layout.game().join("mods/new.jar")).unwrap(),
        b"new"
    );
}

#[tokio::test]
async fn cancellation_before_force_reinstall_keeps_existing_client_files() {
    let f = Fixture::new().await;
    storage::atomic_write(
        &f.packs.layout.game().join("saves/world/level.dat"),
        b"world",
    )
    .unwrap();
    let job = Job::default();
    job.cancel.cancel();
    assert!(f.packs.force_reinstall(&job).await.is_err());
    assert_eq!(
        fs::read(f.packs.layout.game().join("saves/world/level.dat")).unwrap(),
        b"world"
    );
    assert!(!f.packs.layout.client_reset_pending().unwrap());
}

#[tokio::test]
async fn server_deploy_composes_skipped_changelists_and_preserves_disabled_jar_renames() {
    use crate::deploy::{self, tests::DiskRemote, Baseline, OwnedFile};
    use crate::server::ServerVersion;
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[
            ("minecraft/mods/old.jar", "same"),
            ("minecraft/config/stable.toml", "defaults"),
            ("minecraft/config/changed.toml", "before"),
            ("minecraft/scripts/obsolete.zs", "old script"),
            ("server_config.conf", ""),
        ]),
        None,
        Some(vec![]),
    );
    let middle = f.snapshot(
        "143",
        files(&[
            ("minecraft/mods/middle.jar", "same"),
            ("minecraft/config/stable.toml", "defaults"),
            ("minecraft/config/changed.toml", "middle"),
            ("server_config.conf", ""),
        ]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/old.jar".into(),
            "-minecraft/scripts/obsolete.zs".into(),
            "+minecraft/mods/middle.jar".into(),
            "+minecraft/config/changed.toml".into(),
        ]),
    );
    let target = f.snapshot(
        "145",
        files(&[
            ("minecraft/mods/new.jar", "same"),
            ("minecraft/config/stable.toml", "defaults"),
            ("minecraft/config/changed.toml", "after"),
            ("server_config.conf", "clientMods = []"),
        ]),
        Some(&middle),
        Some(vec![
            "-minecraft/mods/middle.jar".into(),
            "+minecraft/mods/new.jar".into(),
            "+minecraft/config/changed.toml".into(),
            "+server_config.conf".into(),
        ]),
    );
    let old = f
        .packs
        .manifest(base.clone(), &Job::default())
        .await
        .unwrap();
    assert!(old.files.contains_key("server_config.conf"));
    let remote = DiskRemote::new();
    let version = ServerVersion {
        schema: 1,
        version: base.name.clone(),
        commit: base.sha.clone(),
        minecraft: "1.20.1".into(),
        forge: "47.4.10".into(),
    };
    let owned = Baseline {
        schema: 1,
        version: version.clone(),
        files: old
            .files
            .iter()
            .filter_map(|(path, file)| {
                let path = path
                    .strip_prefix("minecraft/")
                    .filter(|p| deploy::payload_path(p))?;
                Some((
                    path.into(),
                    OwnedFile {
                        path: path.into(),
                        file: file.clone(),
                    },
                ))
            })
            .collect(),
    };
    remote.put("auram.json", &serde_json::to_vec(&version).unwrap());
    remote.put(".auram-deploy.json", &serde_json::to_vec(&owned).unwrap());
    remote.put("mods/old.jar.client", b"same");
    remote.put("config/stable.toml", b"custom server setting");
    remote.put("config/changed.toml", b"before");
    remote.put("server.properties", b"private");
    remote.put("mods/custom.jar", b"custom");
    remote.put("scripts/obsolete.zs", b"locally edited old script");
    let mut payload = deploy::tests::payload(
        &f.packs,
        "145",
        &[
            ("mods/new.jar", b"same"),
            ("config/stable.toml", b"defaults"),
            ("config/changed.toml", b"after"),
        ],
    );
    payload.tag = target.clone();
    storage::write_json(
        &f.packs.layout.state("server-deploy-payload.json"),
        &payload,
    )
    .unwrap();
    storage::write_json(
        &f.packs.layout.server().join("auram.json"),
        &ServerVersion {
            version: target.name.clone(),
            commit: target.sha.clone(),
            ..version
        },
    )
    .unwrap();
    f.clear_requests();
    let job = Job::default();
    let plan = deploy::inspect(&f.packs, &remote, &job).await.unwrap();
    assert_eq!(plan.strategy, "changelists");
    assert_eq!(plan.changelists, 2);
    assert_eq!(plan.renames, 1);
    assert_eq!(plan.uploads, 1);
    assert!(remote
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|(op, path)| op != "hash" && (op != "list" || path == "mods")));
    deploy::apply(&f.packs, &remote, plan, &job).await.unwrap();
    assert_eq!(remote.get("mods/new.jar.client").unwrap(), b"same");
    assert!(remote.get("mods/old.jar.client").is_none());
    assert_eq!(
        remote.get("config/stable.toml").unwrap(),
        b"custom server setting"
    );
    assert_eq!(remote.get("config/changed.toml").unwrap(), b"after");
    assert_eq!(remote.get("server.properties").unwrap(), b"private");
    assert_eq!(remote.get("mods/custom.jar").unwrap(), b"custom");
    assert!(remote.get("scripts/obsolete.zs").is_none());
    assert!(
        f.payloads().iter().all(|p| !p.ends_with(".jar")),
        "Intermediate or unchanged mod bytes were downloaded"
    );
    let legacy = DiskRemote::new();
    legacy.put(
        "auram.json",
        &serde_json::to_vec(&json!({"version":139})).unwrap(),
    );
    legacy.put("mods/old.jar.client", b"same");
    legacy.put("config/stable.toml", b"custom server setting");
    legacy.put("config/changed.toml", b"before");
    legacy.put("scripts/obsolete.zs", b"locally edited old script");
    let job = Job::default();
    let plan = deploy::inspect(&f.packs, &legacy, &job).await.unwrap();
    assert_eq!(plan.strategy, "changelists");
    assert_eq!(plan.renames, 1);
    assert_eq!(plan.uploads, 1);
    assert_eq!(plan.removals, 1);
    assert!(legacy
        .requests
        .lock()
        .unwrap()
        .iter()
        .all(|(op, path)| op != "hash" && (op != "list" || path == "mods")));
    deploy::apply(&f.packs, &legacy, plan, &job).await.unwrap();
    assert_eq!(legacy.get("mods/new.jar.client").unwrap(), b"same");
    assert!(legacy.get("mods/old.jar.client").is_none());
    assert_eq!(
        legacy.get("config/stable.toml").unwrap(),
        b"custom server setting"
    );
}

#[tokio::test]
async fn skipped_releases_compose_final_blobs_and_reuse_renames_without_a_cache() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[
            ("minecraft/mods/A.jar", "A"),
            ("minecraft/mods/edit.jar", "original"),
            ("minecraft/config/untouched.toml", "settings"),
        ]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    let middle = f.snapshot(
        "141",
        files(&[
            ("minecraft/mods/B.jar", "A"),
            ("minecraft/mods/edit.jar", "intermediate"),
            ("minecraft/mods/temporary.jar", "temp"),
            ("minecraft/config/untouched.toml", "settings"),
        ]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/A.jar".into(),
            "+minecraft/mods/B.jar".into(),
            "*minecraft/mods/edit.jar".into(),
            "+minecraft/mods/temporary.jar".into(),
        ]),
    );
    let target = f.snapshot(
        "145",
        files(&[
            ("minecraft/mods/C.jar", "A"),
            ("minecraft/mods/edit.jar", "final"),
            ("minecraft/kubejs/名字 #.js", "unicode"),
            ("minecraft/config/untouched.toml", "settings"),
        ]),
        Some(&middle),
        Some(vec![
            "-minecraft/mods/B.jar".into(),
            "+minecraft/mods/C.jar".into(),
            "*minecraft/mods/edit.jar".into(),
            "-minecraft/mods/temporary.jar".into(),
            "+minecraft/kubejs/名字 #.js".into(),
        ]),
    );
    fs::remove_dir_all(f.packs.layout.root.join("cache/blobs")).unwrap();
    storage::atomic_write(&f.packs.layout.game().join("mods/custom.jar"), b"custom").unwrap();
    storage::atomic_write(
        &f.packs.layout.game().join("saves/world/level.dat"),
        b"world",
    )
    .unwrap();
    storage::atomic_write(
        &f.packs.layout.runtime().join("assets/objects/retained"),
        b"asset",
    )
    .unwrap();
    fs::remove_file(f.packs.layout.game().join("config/untouched.toml")).unwrap();
    f.latest(&target);
    f.clear_requests();
    let installed = f.packs.update(false, &Job::default()).await.unwrap();
    assert_eq!(installed.tag.sha, target.sha);
    assert_eq!(
        fs::read(f.packs.layout.game().join("mods/C.jar")).unwrap(),
        b"A"
    );
    assert!(!f.packs.layout.game().join("mods/A.jar").exists());
    assert!(!f.packs.layout.game().join("mods/B.jar").exists());
    assert_eq!(
        fs::read(f.packs.layout.game().join("config/untouched.toml")).unwrap(),
        b"settings"
    );
    assert!(f.packs.layout.game().join("mods/custom.jar").exists());
    assert!(f.packs.layout.game().join("saves/world/level.dat").exists());
    assert_eq!(
        fs::read(f.packs.layout.runtime().join("assets/objects/retained")).unwrap(),
        b"asset"
    );
    let requests = f.payloads();
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert!(requests
        .iter()
        .any(|path| path.ends_with("config/untouched.toml")));
    assert!(requests
        .iter()
        .all(|p| p.starts_with(&format!("/raw/{}/", target.sha))));
    assert!(requests
        .iter()
        .all(|p| !p.contains("C.jar") && !p.contains("B.jar") && !p.contains("temporary")));
    assert!(requests.iter().any(|p| p.contains("%23")));
    f.clear_requests();
    f.packs.update(true, &Job::default()).await.unwrap();
    assert_eq!(
        fs::read(f.packs.layout.game().join("config/untouched.toml")).unwrap(),
        b"settings"
    );
}

#[tokio::test]
async fn sparse_inventory_prunes_unrelated_payload_and_walks_truncated_subtrees() {
    let f = Fixture::new().await;
    let tag = f.snapshot(
        "145",
        files(&[
            ("minecraft/mods/a.jar", "a"),
            ("minecraft/config/nested/a.toml", "cfg"),
            ("minecraft/saves/world/data", "world"),
            ("minecraft/libraries/big.jar", "library"),
            ("minecraft/ignored/no", "ignored"),
            ("server_files/server.properties", "properties"),
            ("tools/unrelated", "tool"),
        ]),
        None,
        Some(vec![]),
    );
    // Force a truncated config recursive response, retaining its valid direct subtree.
    let root: Value = serde_json::from_slice(
        &f.state.lock().unwrap().bodies[&format!("/api/git/trees/{}", tag.sha)],
    )
    .unwrap();
    let mc = root["tree"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == "minecraft")
        .unwrap()["sha"]
        .as_str()
        .unwrap()
        .to_string();
    let tree: Value =
        serde_json::from_slice(&f.state.lock().unwrap().bodies[&format!("/api/git/trees/{mc}")])
            .unwrap();
    let config = tree["tree"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == "config")
        .unwrap()["sha"]
        .as_str()
        .unwrap()
        .to_string();
    f.response(
        &format!("/api/git/trees/{config}?recursive=1"),
        json!({"tree":[],"truncated":true}),
    );
    f.clear_requests();
    let manifest = f.install(&tag).await;
    assert!(manifest
        .files
        .contains_key("minecraft/config/nested/a.toml"));
    assert_eq!(manifest.files.len(), 3);
    assert!(f
        .payloads()
        .iter()
        .all(|p| p.contains("mods/") || p.contains("config/")));
    for excluded in ["saves", "libraries", "ignored"] {
        let sha = tree["tree"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["path"] == excluded)
            .unwrap()["sha"]
            .as_str()
            .unwrap();
        assert!(
            !f.requests().iter().any(|p| p.contains(sha)),
            "traversed {excluded}"
        );
    }
    f.clear_requests();
    let source = f.packs.source();
    let selection = source.selection(&tag, &Job::default()).await.unwrap();
    source
        .inventory(tag, &selection, &Job::default())
        .await
        .unwrap();
    assert!(
        f.requests().is_empty(),
        "Immutable tree and blob caches should avoid repeat HTTP reads"
    );
}

#[tokio::test]
async fn missing_or_inconsistent_chain_falls_back_to_complete_target() {
    for broken in [
        "missing",
        "retargeted",
        "cycle",
        "schema",
        "filter",
        "policy",
    ] {
        let f = Fixture::new().await;
        let base = f.snapshot(
            "139",
            files(&[
                ("minecraft/mods/a.jar", "old"),
                ("minecraft/config/unchanged", "retained"),
            ]),
            None,
            Some(vec![]),
        );
        f.install(&base).await;
        if broken == "policy" {
            let mut old = f.packs.installed().unwrap().unwrap();
            old.policy = 0;
            storage::write_json(&f.packs.layout.client().join(".auram-manifest.json"), &old)
                .unwrap();
        }
        let mut next = files(&[
            ("minecraft/mods/b.jar", "new"),
            ("minecraft/config/unchanged", "retained"),
            ("minecraft/ignored/previously.bin", "now included"),
        ]);
        if broken == "filter" {
            next.insert(".packignore".into(), b"".to_vec());
        }
        let target = f.snapshot(
            "145",
            next,
            Some(&base),
            Some(vec![
                "-minecraft/mods/a.jar".into(),
                "+minecraft/mods/b.jar".into(),
                if broken == "filter" {
                    "*.packignore"
                } else {
                    "*auram.json"
                }
                .into(),
            ]),
        );
        let key = format!("/raw/{}/changelist/build%20145.json", target.sha);
        if broken == "missing" {
            f.state.lock().unwrap().bodies.remove(&key);
        }
        if broken == "retargeted" {
            f.response(
                "/api/git/ref/tags/139",
                json!({"object":{"type":"commit","sha":hash(b"wrong")}}),
            );
        }
        if broken == "cycle" || broken == "schema" {
            let mut value: Value =
                serde_json::from_slice(&f.state.lock().unwrap().bodies[&key]).unwrap();
            if broken == "schema" {
                value["schema"] = json!(99);
            } else {
                value["previousVersion"] = json!("145");
                value["previousCommit"] = json!(target.sha);
            }
            // Alter both published blob metadata and its body, keeping integrity verification meaningful.
            let bytes = serde_json::to_vec(&value).unwrap();
            let mut state = f.state.lock().unwrap();
            state.bodies.insert(key.clone(), bytes.clone());
            for body in state.bodies.values_mut() {
                if let Ok(mut tree) = serde_json::from_slice::<Value>(body) {
                    if let Some(entries) = tree.get_mut("tree").and_then(Value::as_array_mut) {
                        for entry in entries {
                            if entry["path"]
                                .as_str()
                                .is_some_and(|p| p.ends_with("build 145.json"))
                            {
                                entry["sha"] = json!(blob(&bytes));
                                entry["size"] = json!(bytes.len());
                            }
                        }
                        *body = serde_json::to_vec(&tree).unwrap();
                    }
                }
            }
        }
        fs::remove_file(f.packs.layout.game().join("config/unchanged")).unwrap();
        f.latest(&target);
        f.clear_requests();
        let installed = f.packs.update(false, &Job::default()).await.unwrap();
        assert_eq!(installed.tag.sha, target.sha, "{broken}");
        assert!(
            f.packs.layout.game().join("config/unchanged").exists(),
            "{broken}: fallback must inspect unchanged files"
        );
        assert!(!f.packs.layout.game().join("mods/a.jar").exists());
    }
}

#[tokio::test]
async fn exact_legacy_baseline_works_without_a_baseline_changelist() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "1.0.7",
        files(&[("minecraft/mods/legacy.jar", "same")]),
        None,
        None,
    );
    f.install(&base).await;
    let target = f.snapshot(
        "139",
        files(&[("minecraft/mods/new.jar", "same")]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/legacy.jar".into(),
            "+minecraft/mods/new.jar".into(),
        ]),
    );
    f.latest(&target);
    f.clear_requests();
    f.packs.update(false, &Job::default()).await.unwrap();
    assert!(f.payloads().is_empty());
    assert!(!f
        .requests()
        .iter()
        .any(|r| r == &format!("/raw/{}/auram.json", base.sha)));
    assert!(!f.packs.layout.game().join("mods/legacy.jar").exists());
    assert!(f.packs.layout.game().join("mods/new.jar").exists());
}

#[tokio::test]
async fn failed_payload_keeps_the_old_commit_and_all_owned_files() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/old.jar", "old")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    let target = f.snapshot(
        "141",
        files(&[("minecraft/mods/new.jar", "new")]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/old.jar".into(),
            "+minecraft/mods/new.jar".into(),
        ]),
    );
    f.state
        .lock()
        .unwrap()
        .bodies
        .remove(&format!("/raw/{}/minecraft/mods/new.jar", target.sha));
    f.latest(&target);
    assert!(f.packs.update(false, &Job::default()).await.is_err());
    assert_eq!(f.packs.installed().unwrap().unwrap().tag.sha, base.sha);
    assert!(f.packs.layout.game().join("mods/old.jar").exists());
    assert!(!f.packs.layout.game().join("mods/new.jar").exists());
}

#[test]
fn paths_preserve_bytes_and_inventory_rejects_collisions_and_unsupported_modes() {
    let release = Release {
        version: 145,
        changelist: "custom.json".into(),
    };
    let mut list:Changelist=serde_json::from_value(json!({"schema":1,"version":145,"previousVersion":null,"previousCommit":null,"contentCommit":hash(b"content"),"changes":["+minecraft/名前 with\ttab\nand newline"]})).unwrap();
    assert!(list
        .plan(&release)
        .unwrap()
        .contains_key("minecraft/名前 with\ttab\nand newline"));
    for entry in ["", "+../escape", "+/absolute", "?file", "+a\\b", "+a/./b"] {
        list.changes = vec![entry.into()];
        assert!(list.plan(&release).is_err());
    }
    list.changes = vec!["+a".into(), "*a".into()];
    assert!(list.plan(&release).is_err());
    let file = PackFile {
        sha: blob(b"x"),
        size: 1,
        mode: "100644".into(),
        source: None,
    };
    for (a, b) in [
        ("minecraft/mods/A.jar", "minecraft/mods/a.jar"),
        ("minecraft/café", "minecraft/cafe\u{301}"),
        ("minecraft/one", "minecraft/ONE/child"),
    ] {
        let manifest = Manifest {
            schema: 1,
            policy: 1,
            tag: PackTag {
                name: "1".into(),
                sha: hash(b"tag"),
            },
            files: BTreeMap::from([(a.into(), file.clone()), (b.into(), file.clone())]),
        };
        assert!(validate_inventory(&manifest).is_err());
    }
    assert!(!Checksum::GitBlob(blob(b"a"))
        .verify(Path::new("/nonexistent"))
        .unwrap_or(false));
    for (kind, mode) in [("blob", "120000"), ("commit", "160000")] {
        assert!(Entry {
            path: "unsafe".into(),
            sha: hash(b"object"),
            kind: kind.into(),
            mode: mode.into(),
            size: Some(1)
        }
        .file()
        .is_err());
    }
}

#[tokio::test]
async fn legacy_tag_discovery_paginates_and_supports_lightweight_tags() {
    let f = Fixture::new().await;
    let tag = f.snapshot("1.0.10", files(&[]), None, None);
    f.response(
        "/api/git/ref/tags/1.0.10",
        json!({"object":{"type":"commit","sha":tag.sha}}),
    );
    f.response(
        "/api/tags?per_page=100&page=1",
        Value::Array(
            (0..100)
                .map(|n| json!({"name":format!("unrelated-{n}")}))
                .collect(),
        ),
    );
    f.response(
        "/api/tags?per_page=100&page=2",
        json!([{"name":"1.0.9"},{"name":"1.0.10"}]),
    );
    assert_eq!(f.packs.latest().await.unwrap().sha, tag.sha);
    assert!(f.requests().iter().any(|p| p.ends_with("page=2")));
}

#[tokio::test]
async fn case_only_rename_preserves_bytes_and_updates_the_actual_filename() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/A.jar", "same")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    let target = f.snapshot(
        "141",
        files(&[("minecraft/mods/a.jar", "same")]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/A.jar".into(),
            "+minecraft/mods/a.jar".into(),
        ]),
    );
    f.latest(&target);
    f.clear_requests();
    f.packs.update(false, &Job::default()).await.unwrap();
    let names = fs::read_dir(f.packs.layout.game().join("mods"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect::<Vec<_>>();
    assert_eq!(names, vec![std::ffi::OsString::from("a.jar")]);
    assert!(f.payloads().is_empty());
}

#[tokio::test]
async fn server_source_reads_reuse_verified_client_files_after_cache_eviction() {
    let f = Fixture::new().await;
    let tag = f.snapshot(
        "145",
        files(&[("minecraft/mods/client-and-server.jar", "shared")]),
        None,
        Some(vec![]),
    );
    let manifest = f.install(&tag).await;
    fs::remove_dir_all(f.packs.layout.root.join("cache/blobs")).unwrap();
    f.clear_requests();
    let file = f
        .packs
        .file(
            &manifest,
            "minecraft/mods/client-and-server.jar",
            &Job::default(),
        )
        .await
        .unwrap();
    assert_eq!(fs::read(file).unwrap(), b"shared");
    assert!(f.requests().is_empty());
}

#[tokio::test]
async fn corrupt_metadata_cache_is_replaced_and_repair_still_checks_disk() {
    let f = Fixture::new().await;
    let tag = f.snapshot(
        "145",
        files(&[("minecraft/mods/a.jar", "a")]),
        None,
        Some(vec![]),
    );
    f.install(&tag).await;
    let cache = f
        .packs
        .layout
        .state(&format!("git-trees/{}-direct.json", tag.sha));
    for broken in [
        b"{broken JSON".to_vec(),
        serde_json::to_vec(&json!({"tree":[],"truncated":true})).unwrap(),
    ] {
        storage::atomic_write(&cache, &broken).unwrap();
        f.clear_requests();
        f.packs.update(true, &Job::default()).await.unwrap();
        assert!(f
            .requests()
            .contains(&format!("/api/git/trees/{}", tag.sha)));
        assert!(f.payloads().is_empty());
    }
    fs::remove_file(f.packs.layout.game().join("mods/a.jar")).unwrap();
    storage::atomic_write(&f.packs.source().snapshot(&tag.sha), b"{broken JSON").unwrap();
    f.latest(&tag);
    f.packs.update(false, &Job::default()).await.unwrap();
    assert!(f.packs.layout.game().join("mods/a.jar").exists());
}

#[tokio::test]
async fn cancelling_metadata_discovery_interrupts_the_http_request() {
    let f = Fixture::new().await;
    let tag = f.snapshot(
        "145",
        files(&[("minecraft/mods/installed.jar", "valid")]),
        None,
        Some(vec![]),
    );
    f.install(&tag).await;
    let mut packs = f.packs.clone();
    let started = Arc::new(tokio::sync::Notify::new());
    let signal = started.clone();
    let app = Router::new().route(
        "/main/auram.json",
        get(move || {
            let signal = signal.clone();
            async move {
                signal.notify_one();
                std::future::pending::<String>().await
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    packs.repository.raw = format!("http://{address}/");
    let job = Job::default();
    let cancel = job.cancel.clone();
    let running = tokio::spawn(async move { packs.update(false, &job).await });
    tokio::time::timeout(std::time::Duration::from_secs(3), started.notified())
        .await
        .unwrap();
    cancel.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), running)
        .await
        .unwrap()
        .unwrap();
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn executable_mode_changes_use_private_copies_of_cached_blobs() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new().await;
    let tag = f.snapshot(
        "139",
        files(&[("minecraft/scripts/tool.sh", "original")]),
        None,
        Some(vec![]),
    );
    let base = f.install(&tag).await;
    let mut desired = base.clone();
    let file = desired.files.get_mut("minecraft/scripts/tool.sh").unwrap();
    file.mode = "100755".into();
    let cache = f.packs.blob_path(file);
    f.clear_requests();
    f.packs
        .reconcile(
            &f.packs.layout.client(),
            &f.packs.layout.state("tx"),
            Some(&base),
            &desired,
            &Job::default(),
            false,
        )
        .await
        .unwrap();
    let target = f.packs.layout.game().join("scripts/tool.sh");
    assert_ne!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o111,
        0
    );
    assert_eq!(
        fs::metadata(&cache).unwrap().permissions().mode() & 0o111,
        0
    );
    fs::write(target, b"user edit").unwrap();
    assert_eq!(fs::read(cache).unwrap(), b"original");
    assert!(f.payloads().is_empty());
}

#[tokio::test]
#[ignore = "Live GitHub metadata smoke test; run explicitly on the development machine"]
async fn published_build145_chains_and_jar_rename_identities() {
    let temp = tempfile::tempdir().unwrap();
    let layout = Layout::new(temp.path().to_owned()).unwrap();
    let packs = Packs::new(layout.clone(), Downloader::new(&layout).unwrap());
    let source = packs.source();
    let job = Job::default();
    let old = source.resolve("139", &job).await.unwrap();
    let target = source.resolve("145", &job).await.unwrap();
    assert_eq!(target.sha, "73c6252eb99a6d8cd502e2cdca33f1a06179ce15");
    let selection = source.selection(&old, &job).await.unwrap();
    let base = source.inventory(old, &selection, &job).await.unwrap();
    let selection = source.selection(&target, &job).await.unwrap();
    let (final_manifest, paths, count) = source
        .delta(&base, &target, &selection, &job)
        .await
        .unwrap();
    assert_eq!(count, 3);
    assert!(!paths.is_empty());
    let previous = source.resolve("143", &job).await.unwrap();
    let policy = source.selection(&previous, &job).await.unwrap();
    let baseline = source.inventory(previous, &policy, &job).await.unwrap();
    let (direct, _, count) = source
        .delta(&baseline, &target, &selection, &job)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(direct.files, final_manifest.files);
    for (old, new) in [
        ("Auram.jar", "AuramCore-1.0.5.jar"),
        ("Imperium.jar", "Imperium-1.0.0.jar"),
        ("Satiscraftory.jar", "Satiscraftory-1.0.0.jar"),
    ] {
        let before = &baseline.files[&format!("minecraft/mods/{old}")];
        let after = &direct.files[&format!("minecraft/mods/{new}")];
        assert_eq!(before.sha, after.sha, "{old} → {new}");
        assert!(
            !packs.blob_path(after).exists(),
            "Planning must never download jar bodies"
        );
        println!("Verified unchanged blob for {old} → {new}: {}", after.sha);
    }
    println!("Live 139 → 145: 3 changelists, {} selected paths, metadata bodies {} bytes, zero jar-body downloads",paths.len(),packs.net.transferred_bytes());
}

#[tokio::test]
async fn exhausted_changelist_rate_limits_do_not_trigger_a_full_inventory() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/a.jar", "old")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    let target = f.snapshot(
        "145",
        files(&[("minecraft/mods/b.jar", "new")]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/a.jar".into(),
            "+minecraft/mods/b.jar".into(),
        ]),
    );
    f.latest(&target);
    let limited = format!("/api/git/commits/{}", target.sha);
    let minecraft = {
        let mut state = f.state.lock().unwrap();
        state.limited.insert(limited.clone());
        state.requests.clear();
        let root: Value =
            serde_json::from_slice(&state.bodies[&format!("/api/git/trees/{}", target.sha)])
                .unwrap();
        root["tree"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == "minecraft")
            .unwrap()["sha"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let error = f
        .packs
        .update_required(false, &Job::default(), None)
        .await
        .unwrap_err();
    assert!(crate::download::unavailable(&error));
    assert_eq!(f.packs.installed().unwrap().unwrap().tag.sha, base.sha);
    let state = f.state.lock().unwrap();
    assert_eq!(
        state
            .requests
            .iter()
            .filter(|path| *path == &limited)
            .count(),
        5
    );
    assert!(!state
        .requests
        .iter()
        .any(|path| path.starts_with(&format!("/api/git/trees/{minecraft}"))));
}

#[tokio::test]
async fn startup_preparation_updates_real_files_and_retains_worlds_and_shared_caches() {
    use crate::startup::PackState;
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/a.jar", "old")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    let world = f.packs.layout.game().join("saves/my-world/level.dat");
    let asset = f.packs.layout.runtime().join("assets/objects/shared");
    storage::atomic_write(&world, b"world").unwrap();
    storage::atomic_write(&asset, b"asset").unwrap();
    let target = f.snapshot(
        "145",
        files(&[("minecraft/mods/b.jar", "new")]),
        Some(&base),
        Some(vec![
            "-minecraft/mods/a.jar".into(),
            "+minecraft/mods/b.jar".into(),
        ]),
    );
    f.latest(&target);
    let result = f.packs.prepare_installed(&Job::default()).await.unwrap();
    assert_eq!(result.state, PackState::Ready);
    assert_eq!(result.version.as_deref(), Some("145"));
    assert_eq!(f.packs.installed().unwrap().unwrap().tag.sha, target.sha);
    assert_eq!(
        fs::read(f.packs.layout.game().join("mods/b.jar")).unwrap(),
        b"new"
    );
    assert!(!f.packs.layout.game().join("mods/a.jar").exists());
    assert_eq!(fs::read(world).unwrap(), b"world");
    assert_eq!(fs::read(asset).unwrap(), b"asset");
    f.clear_requests();
    assert_eq!(
        f.packs
            .prepare_installed(&Job::default())
            .await
            .unwrap()
            .state,
        PackState::Ready
    );
    assert!(f.payloads().iter().all(|path| !path.ends_with(".jar")));
}

#[tokio::test]
async fn startup_uses_installed_pack_after_an_actual_connection_failure() {
    use crate::startup::PackState;
    let mut f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/a.jar", "old")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    f.packs.repository.raw = format!("http://{address}/raw/");
    f.packs.repository.api = format!("http://{address}/api");
    let result = f.packs.prepare_installed(&Job::default()).await.unwrap();
    assert_eq!(result.state, PackState::Offline);
    assert!(result.allows_launch());
    assert!(result.detail.is_some());
    assert_eq!(f.packs.installed().unwrap().unwrap().tag.sha, base.sha);
    assert_eq!(
        fs::read(f.packs.layout.game().join("mods/a.jar")).unwrap(),
        b"old"
    );
}

#[tokio::test]
async fn startup_bounds_the_actual_metadata_request_and_does_not_probe_connectivity() {
    use crate::startup::PackState;
    let f = Fixture::new().await;
    let base = f.snapshot("139", files(&[]), None, Some(vec![]));
    f.install(&base).await;
    f.latest(&base);
    f.clear_requests();
    f.state.lock().unwrap().delay = std::time::Duration::from_millis(200);
    let result = f
        .packs
        .prepare_installed_with_timeout(&Job::default(), std::time::Duration::from_millis(40))
        .await
        .unwrap();
    assert_eq!(result.state, PackState::Offline);
    assert!(f
        .requests()
        .iter()
        .any(|path| path == "/raw/main/auram.json"));
    assert_eq!(f.packs.installed().unwrap().unwrap().tag.sha, base.sha);
}

#[tokio::test]
async fn startup_does_not_treat_invalid_metadata_or_corrupt_update_bytes_as_offline() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/a.jar", "old")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    f.response("/raw/main/auram.json", json!({"version":"invalid"}));
    assert!(f.packs.prepare_installed(&Job::default()).await.is_err());
    let target = f.snapshot(
        "145",
        files(&[("minecraft/mods/a.jar", "new")]),
        Some(&base),
        Some(vec!["+minecraft/mods/a.jar".into()]),
    );
    f.latest(&target);
    f.state.lock().unwrap().bodies.insert(
        format!("/raw/{}/minecraft/mods/a.jar", target.sha),
        b"bad".to_vec(),
    );
    let error = f
        .packs
        .prepare_installed(&Job::default())
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("integrity"));
    assert_eq!(f.packs.installed().unwrap().unwrap().tag.sha, base.sha);
    assert_eq!(
        fs::read(f.packs.layout.game().join("mods/a.jar")).unwrap(),
        b"old"
    );
}

#[tokio::test]
async fn startup_cancellation_keeps_the_previous_pack_and_does_not_grant_offline_launch() {
    let f = Fixture::new().await;
    let base = f.snapshot(
        "139",
        files(&[("minecraft/mods/a.jar", "old")]),
        None,
        Some(vec![]),
    );
    f.install(&base).await;
    let job = Job::default();
    job.cancel.cancel();
    assert!(f
        .packs
        .prepare_installed(&job)
        .await
        .unwrap_err()
        .to_string()
        .contains("cancelled"));
    assert_eq!(f.packs.installed().unwrap().unwrap().tag.sha, base.sha);
}

#[tokio::test]
async fn startup_with_no_installation_leaves_initial_install_explicit() {
    use crate::startup::PackState;
    let f = Fixture::new().await;
    let result = f.packs.prepare_installed(&Job::default()).await.unwrap();
    assert_eq!(result.state, PackState::NotInstalled);
    assert!(!result.allows_launch());
    assert!(f.requests().is_empty());
}

#[tokio::test]
async fn first_pack_install_uses_the_location_selected_before_installing() {
    let f = Fixture::new().await;
    let source = f.packs.layout.clone();
    let destination = tempfile::tempdir().unwrap();
    let locations = crate::data_location::Locations {
        default_root: source.root.clone(),
        control: destination.path().join("location-control"),
        folder_name: "AuramLauncher".into(),
    };

    assert!(f.packs.installed().unwrap().is_none());
    let target = locations.destination(Some(destination.path())).unwrap();
    let outcome = locations
        .relocate(&source, target.clone(), &Job::default())
        .unwrap();
    assert!(outcome.restart);
    assert_eq!(locations.resolve().unwrap(), target);
    assert!(f.requests().is_empty());

    let reopened_layout = Layout::new(locations.resolve().unwrap()).unwrap();
    let mut reopened = Packs::new(
        reopened_layout.clone(),
        Downloader::new(&reopened_layout).unwrap(),
    );
    reopened.repository = f.packs.repository.clone();
    assert!(reopened.installed().unwrap().is_none());

    let latest = f.snapshot(
        "161",
        files(&[("minecraft/config/first.cfg", "first installation")]),
        None,
        Some(vec![]),
    );
    f.latest(&latest);
    let installed = reopened.update(false, &Job::default()).await.unwrap();
    assert_eq!(installed.tag.sha, latest.sha);
    assert_eq!(installed.tag.name, latest.name);
    assert_eq!(
        fs::read(target.join("client/minecraft/config/first.cfg")).unwrap(),
        b"first installation"
    );
    assert!(!source.root.exists());
}
