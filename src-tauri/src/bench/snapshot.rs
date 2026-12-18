use super::{inputs, stage};
use crate::{
    download::{Checksum, Download, Downloader},
    jobs::Job,
    runtime::file_sha256,
    storage::{self, Layout},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

const SIZE_LIMIT: u64 = 128 << 30;
const INDEX_LIMIT: usize = 32 << 20;
const MAGIC: &[u8; 8] = b"AURAMBN1";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Snapshot {
    schema: u32,
    seed: i64,
    versions: Value,
    build_sha256: String,
    completion: Value,
    world_sha256: String,
    files: BTreeMap<String, (u64, String)>,
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

impl Snapshot {
    fn index(source: &Path, job: &Job) -> Result<Self> {
        let summary: Value = storage::read_json(&source.join("summary.json"))?;
        ensure!(
            summary["status"] == "complete",
            "Only package completed, stopped snapshots"
        );
        let metadata: Value = storage::read_json(&source.join("inputs.json"))?;
        let root = storage::safe_join(source, "world")?;
        let mut hashes = inputs::inventory(&root, job)?;
        hashes.remove("session.lock");
        let world_sha256 = inputs::digest(&hashes)?;
        let mut files = BTreeMap::new();
        for (name, hash) in hashes {
            let len = fs::metadata(storage::safe_join(&root, &name)?)?.len();
            files.insert(name, (len, hash));
        }
        Ok(Self {
            schema: 1,
            seed: metadata["seed"].as_i64().context("Missing seed")?,
            versions: metadata["versions"].clone(),
            build_sha256: metadata["buildSha256"]
                .as_str()
                .context("Missing build")?
                .into(),
            completion: summary["completion"].clone(),
            world_sha256,
            files,
        })
    }

    fn validate(&self) -> Result<u64> {
        ensure!(
            self.schema == 1
                && self.files.len() <= 200_000
                && self.files.contains_key("level.dat")
                && !self.files.contains_key("session.lock"),
            "Invalid world index"
        );
        let mut total = 0u64;
        let mut hashes = BTreeMap::new();
        for (name, (size, hash)) in &self.files {
            storage::validate_relative(name)?;
            ensure!(
                name.len() <= 1024
                    && name.split('/').all(|part| !part.is_empty() && part != ".")
                    && *size <= SIZE_LIMIT - total,
                "Invalid world path or expanded size"
            );
            total += size;
            hashes.insert(name.clone(), hash.clone());
        }
        ensure!(
            inputs::digest(&hashes)? == self.world_sha256,
            "Inconsistent snapshot hash"
        );
        Ok(total)
    }
}

fn transfer(
    mut reader: impl Read,
    mut writer: impl Write,
    size: u64,
    expected: &str,
    job: &Job,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    let mut left = size;
    while left > 0 {
        job.check()?;
        let len = left.min(buffer.len() as u64) as usize;
        reader.read_exact(&mut buffer[..len])?;
        hash.update(&buffer[..len]);
        writer.write_all(&buffer[..len])?;
        left -= len as u64;
    }
    ensure!(
        hex::encode(hash.finalize()) == expected,
        "File hash mismatch"
    );
    Ok(())
}

pub fn package(source: &Path, output: &Path, compare_gzip: bool, job: &Job) -> Result<Value> {
    let _lease = stage::snapshot_lease(source)?;
    let root = source.join("world").canonicalize()?;
    ensure!(
        !parent(output).canonicalize()?.starts_with(&root),
        "Write the package outside the snapshot"
    );
    let snapshot = Snapshot::index(source, job)?;
    let bytes = snapshot.validate()?;
    let index = serde_json::to_vec(&snapshot)?;
    ensure!(index.len() <= INDEX_LIMIT, "World index too large");
    let write = |writer: &mut dyn Write| -> Result<()> {
        writer.write_all(MAGIC)?;
        writer.write_all(&(index.len() as u32).to_le_bytes())?;
        writer.write_all(&index)?;
        for (name, (length, hash)) in &snapshot.files {
            job.check()?;
            let file = File::open(storage::safe_join(&root, name)?)?;
            ensure!(
                file.metadata()?.len() == *length,
                "Changed snapshot: {name}"
            );
            transfer(file, &mut *writer, *length, hash, job).with_context(|| name.clone())?;
        }
        Ok(())
    };
    let mut report = json!({"schema":1,"worldSha256":snapshot.world_sha256,"files":snapshot.files.len(),"expandedBytes":bytes});
    if compare_gzip {
        job.detail("bench", "Compressing baseline (gzip 6)");
        let start = Instant::now();
        let mut gzip = flate2::write::GzEncoder::new(
            tempfile::tempfile_in(parent(output))?,
            flate2::Compression::default(),
        );
        write(&mut gzip)?;
        let size = gzip.finish()?.metadata()?.len();
        report["gzip6"] = json!({"bytes":size,"elapsedMs":start.elapsed().as_millis()});
    }
    job.detail("bench", "Compressing world (Zstandard 19)");
    let start = Instant::now();
    let mut temporary = tempfile::NamedTempFile::new_in(parent(output))?;
    let mut stream = zstd::Encoder::new(&mut temporary, 19)?;
    stream.include_checksum(true)?;
    write(&mut stream)?;
    stream.finish()?.as_file().sync_all()?;
    report["zstd19"] = json!({"bytes":temporary.as_file().metadata()?.len(),"elapsedMs":start.elapsed().as_millis()});
    report["sha256"] = json!(file_sha256(temporary.path())?);
    job.check()?;
    temporary.persist_noclobber(output)?;
    report["archive"] = json!(output);
    Ok(report)
}

pub fn import(archive: &Path, expected: &str, output: &Path, job: &Job) -> Result<Value> {
    job.detail("bench", "Verifying world archive");
    ensure!(
        file_sha256(archive)?.eq_ignore_ascii_case(expected),
        "Archive SHA-256 mismatch"
    );
    let mut decoder = zstd::Decoder::new(File::open(archive)?)?;
    decoder.window_log_max(27)?;
    let mut magic = [0; 8];
    decoder.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "Not an AuramBench v1 snapshot");
    let mut number = [0; 4];
    decoder.read_exact(&mut number)?;
    let len = u32::from_le_bytes(number) as usize;
    ensure!(len <= INDEX_LIMIT, "Index too large");
    let mut index = vec![0; len];
    decoder.read_exact(&mut index)?;
    let snapshot: Snapshot = serde_json::from_slice(&index)?;
    let total = snapshot.validate()?;
    fs::create_dir(output).context("Select a new snapshot directory")?;
    let lease = File::create_new(output.join("run.lock"))?;
    lease.try_lock()?;
    let summary = output.join("summary.json");
    storage::write_json(&summary, &json!({"schema":1,"status":"incomplete"}))?;
    let temp = tempfile::Builder::new()
        .prefix("unpacking-")
        .tempdir_in(output)?;
    let mut done = 0;
    for (name, (length, hash)) in &snapshot.files {
        job.check()?;
        let target = storage::safe_join(temp.path(), name)?;
        fs::create_dir_all(parent(&target))?;
        transfer(&mut decoder, File::create_new(target)?, *length, hash, job)
            .with_context(|| name.clone())?;
        done += length;
        job.progress("bench", "Restoring terrain", done, total);
    }
    ensure!(decoder.read(&mut [0u8; 1])? == 0, "Trailing snapshot data");
    job.check()?;
    let result = json!({"schema":1,"status":"complete","worldSha256":snapshot.world_sha256,"archiveSha256":expected,"completion":snapshot.completion,"world":output.join("world")});
    storage::write_json(
        &output.join("inputs.json"),
        &json!({"schema":1,"versions":snapshot.versions,"buildSha256":snapshot.build_sha256,"seed":snapshot.seed}),
    )?;
    fs::rename(temp.path(), output.join("world"))?;
    storage::write_json(&summary, &result)?;
    Ok(result)
}

pub async fn fetch(
    layout: &Layout,
    url: &str,
    bytes: u64,
    sha256: &str,
    job: &Job,
) -> Result<PathBuf> {
    let address = url::Url::parse(url)?;
    ensure!(
        address.scheme() == "https"
            || address.scheme() == "http"
                && matches!(address.host_str(), Some("127.0.0.1" | "[::1]")),
        "Use HTTPS or a loopback fixture"
    );
    ensure!(
        (1..=SIZE_LIMIT).contains(&bytes)
            && sha256.len() == 64
            && sha256.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Expected trusted size and SHA-256"
    );
    let cache = storage::safe_join(&layout.root, "cache/bench/worlds")?;
    fs::create_dir_all(&cache)?;
    let key = sha256.to_ascii_lowercase();
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(storage::safe_join(&cache, &format!("{key}.lock"))?)?;
    lock.try_lock()
        .context("This snapshot is already downloading; retry after it finishes")?;
    let target = storage::safe_join(&cache, &format!("{key}.abworld"))?;
    Downloader::new(layout)?
        .get(
            &Download {
                label: Some("Benchmark terrain".into()),
                url: url.into(),
                target: target.clone(),
                size: Some(bytes),
                checksum: Checksum::Sha256(key),
            },
            job,
        )
        .await?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{HeaderMap, Response},
        routing::get,
        Router,
    };
    use futures_util::StreamExt;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };

    fn fixture(root: &Path) -> Result<PathBuf> {
        fs::write(root.join("run.lock"), [])?;
        storage::write_json(&root.join("summary.json"), &json!({"status":"complete"}))?;
        storage::write_json(
            &root.join("inputs.json"),
            &json!({"seed":104729,"buildSha256":"fixture"}),
        )?;
        for name in [
            "level.dat",
            "dimensions/mod/chamber/region/c.7.0.mcc",
            "entities/r.0.0.mca",
            "DIM-1/poi/r.1.0.mca",
            "data/machines.dat",
            "session.lock",
        ] {
            let file = root.join("world").join(name);
            fs::create_dir_all(parent(&file))?;
            fs::write(
                file,
                name.as_bytes()
                    .repeat(if name.ends_with("mcc") { 40_000 } else { 1 }),
            )?;
        }
        let archive = root.join("fixture.abworld");
        package(root, &archive, false, &Job::default())?;
        Ok(archive)
    }

    #[test]
    fn snapshots_preserve_external_chunks_and_reject_corruption() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let job = Job::default();
        let archive = fixture(root)?;
        let output = root.join("restored");
        let mut index = Snapshot::index(root, &job)?;
        let hash = file_sha256(&archive)?;
        import(&archive, &hash, &output, &job)?;
        assert_eq!(
            inputs::digest(&inputs::inventory(&output.join("world"), &job)?)?,
            index.world_sha256
        );
        assert!(!output.join("world/session.lock").exists());
        assert!(import(&archive, &hash, &output, &job).is_err());
        let bad = root.join("truncated");
        File::options()
            .write(true)
            .open(&archive)?
            .set_len(fs::metadata(&archive)?.len() - 7)?;
        assert!(import(&archive, &hash, &bad, &job).is_err());
        assert!(!bad.exists());
        assert!(import(&archive, &file_sha256(&archive)?, &bad, &job).is_err());
        assert!(!bad.join("world").exists());
        for (name, len) in [
            ("../level.dat", 0),
            ("nul.txt", 0),
            ("data/oversized", SIZE_LIMIT + 1),
        ] {
            index.files.insert(name.into(), (len, hash.clone()));
            assert!(index.validate().is_err());
            index.files.remove(name);
        }
        Ok(())
    }

    #[tokio::test]
    async fn download_resumes_then_reuses_only_verified_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let archive = fixture(root)?;
        let hash = file_sha256(&archive)?;
        let payload = fs::read(&archive)?;
        let size = payload.len() as u64;
        let layout = Layout::new(root.join("data"))?;
        let calls = Arc::new(AtomicUsize::default());
        let requests = calls.clone();
        let app = Router::new().route(
            "/snapshot",
            get(move |headers: HeaderMap| {
                let payload = payload.clone();
                let index = requests.fetch_add(1, Ordering::SeqCst);
                async move {
                    if index == 0 {
                        let stream = futures_util::stream::once(async move {
                            Ok::<_, std::io::Error>(payload[..100].to_vec())
                        })
                        .chain(futures_util::stream::pending());
                        return Response::new(Body::from_stream(stream));
                    }
                    if index == 1 {
                        assert_eq!(headers["range"], "bytes=100-");
                        return Response::builder()
                            .status(206)
                            .header("content-range", format!("bytes 100-{}/{size}", size - 1))
                            .body(Body::from(payload[100..].to_vec()))
                            .unwrap();
                    }
                    Response::new(Body::from(payload))
                }
            }),
        );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/snapshot", socket.local_addr()?);
        let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        let cancel = Job::default();
        let interrupted = fetch(&layout, &url, size, &hash, &cancel);
        let stop = async {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if fs::read_dir(layout.root.join("downloads"))
                        .unwrap()
                        .flatten()
                        .any(|entry| {
                            entry.path().extension().is_some_and(|ext| ext == "part")
                                && entry.metadata().unwrap().len() == 100
                        })
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            cancel.cancel.cancel();
        };
        assert!(tokio::join!(interrupted, stop).0.is_err());
        let job = Job::default();
        let cached = fetch(&layout, &url, size, &hash, &job).await?;
        import(&cached, &hash, &root.join("restored"), &job)?;
        fetch(&layout, &url, size, &hash, &job).await?;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        fs::write(&cached, vec![0; size as usize])?;
        fetch(&layout, &url, size, &hash, &job).await?;
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(file_sha256(&cached)?, hash);
        server.abort();
        Ok(())
    }
}
