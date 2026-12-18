use crate::{
    download::{Checksum, Download, Downloader},
    jobs::Job,
    local_work,
    storage::{self, Layout},
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
pub mod distribution;
mod distribution_source;
#[cfg(test)]
mod distribution_tests;
pub mod git_transport;
mod replacement;
mod settings;
mod source;
mod system_git;
mod world_configs;
pub use source::Repository;
use source::{Selection, Source, CLIENT_POLICY};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackTag {
    pub name: String,
    pub sha: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackFile {
    pub sha: String,
    pub size: u64,
    #[serde(default = "regular_mode")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    #[serde(default)]
    pub policy: u32,
    pub tag: PackTag,
    pub files: BTreeMap<String, PackFile>,
}
fn regular_mode() -> String {
    "100644".into()
}

#[derive(Clone)]
pub struct Packs {
    pub layout: Layout,
    pub net: Downloader,
    repository: Repository,
    catalogs: std::sync::Arc<std::sync::Mutex<BTreeMap<String, distribution::Catalog>>>,
    catalog_misses: std::sync::Arc<std::sync::Mutex<BTreeMap<String, std::time::Instant>>>,
}
type FileChange = (String, Option<PathBuf>);
const CLIENT_SYNC: &str = ".auram-client-sync-v1";

fn client_synced(root: &Path, tag: &PackTag) -> Result<bool> {
    match fs::read(storage::safe_join(root, CLIENT_SYNC)?) {
        Ok(bytes) => Ok(bytes == tag.sha.as_bytes()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

enum ClientRequest {
    Latest,
    Repair,
    Switch(PackTag),
    Pinned(PackTag),
}

struct Reconciliation {
    manifest: Manifest,
    downloads: Vec<Download>,
    changes: Vec<FileChange>,
    settings: Vec<settings::Pending>,
    backup: PathBuf,
}
#[derive(Default)]
struct InspectedFile {
    baseline: Option<(String, PackFile)>,
    download: Option<Download>,
    change: Option<FileChange>,
    setting: Option<settings::Pending>,
}
#[derive(Clone, Copy)]
enum ReconcileScope {
    Client,
    ClientVersion,
    Server,
    Runtime,
}
impl Packs {
    pub(crate) async fn recover_scoped_pack(&self, root: &Path) -> Result<bool> {
        let root = root.to_owned();
        local_work::blocking(move || replacement::recover(&root)).await
    }
    pub async fn server_changelists(
        &self,
        version: &str,
        commit: &str,
        target: &PackTag,
        job: &Job,
    ) -> Result<(Manifest, BTreeSet<String>, usize)> {
        if let Some(catalog) = distribution_source::catalog(self, target, job).await? {
            let tag = std::iter::once(&catalog.target)
                .chain(catalog.history.iter().filter_map(|link| link.base.as_ref()))
                .find(|tag| tag.name == version)
                .context("Signed distribution history does not reach the server version")?
                .clone();
            if !commit.is_empty() && commit != tag.sha {
                bail!("Remote version commit disagrees with signed release history");
            }
            let count = catalog
                .route(&tag)
                .context("No signed server update route")?;
            let previous = catalog
                .at(&tag)
                .context("Signed history cannot reconstruct the previous server profile")?;
            previous.validate()?;
            let base = previous.manifest();
            let config = previous
                .files
                .get("server_config.conf")
                .context("Previous pack has no server configuration")?;
            let path = self.layout.root.join("cache/blobs").join(&config.sha);
            if !path.is_file()
                || !Checksum::GitBlob(config.sha.clone()).verify(&path)?
                || !Checksum::Sha256(config.sha256.clone()).verify(&path)?
            {
                distribution_source::sparse(
                    self,
                    &previous,
                    &BTreeMap::from([("server_config.conf".into(), config.clone())]),
                    job,
                )
                .await?;
            }
            let config: crate::server::ServerConfig =
                toml::from_str(&tokio::fs::read_to_string(path).await?)
                    .context("Read the signed previous server configuration")?;
            let changed = base
                .files
                .keys()
                .chain(catalog.files.keys())
                .filter(|path| {
                    base.files.get(*path)
                        != catalog
                            .files
                            .get(*path)
                            .map(distribution::Entry::file)
                            .as_ref()
                })
                .cloned()
                .collect();
            return Ok((config.manifest(&base)?, changed, count));
        }
        let tag = self.source().resolve(version, job).await?;
        if !commit.is_empty() && commit != tag.sha {
            bail!("Remote version commit disagrees with its immutable pack tag");
        }
        let base = self.manifest(tag, job).await?;
        let (_, changes, count) = self
            .source()
            .delta(&base, target, &Selection::Server, job)
            .await?;
        // Translate the old distribution through its own server inclusion rules.
        // This also makes removed/remapped server paths available to the SFTP
        // planner when the remote only has auram.json, without reading mod jars.
        let config: crate::server::ServerConfig = toml::from_str(
            &tokio::fs::read_to_string(self.file(&base, "server_config.conf", job).await?).await?,
        )
        .context("Read the previous pack's server configuration")?;
        Ok((config.manifest(&base)?, changes, count))
    }
    pub fn new(layout: Layout, net: Downloader) -> Self {
        Self {
            layout,
            net,
            repository: Repository::default(),
            catalogs: Default::default(),
            catalog_misses: Default::default(),
        }
    }
    #[cfg(feature = "qa")]
    pub fn with_qa_origin(
        layout: Layout,
        net: Downloader,
        origin: &str,
        fixture_key: Option<&str>,
    ) -> Result<Self> {
        let endpoint = url::Url::parse(origin)?;
        if endpoint.scheme() != "http"
            || endpoint.host_str() != Some("127.0.0.1")
            || endpoint.path() != "/"
            || endpoint.username() != ""
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            bail!("The isolated pack fixture must use a loopback HTTP origin");
        }
        let origin = origin.trim_end_matches('/');
        let mut packs = Self::new(layout, net);
        packs.repository.api = format!("{origin}/api");
        packs.repository.raw = format!("{origin}/raw");
        packs.repository.git = format!("{origin}/git");
        packs.repository.distribution = Some(format!("{origin}/releases"));
        if let Some(key) = fixture_key {
            packs.repository.pack_key = format!("{}\n{key}", packs.repository.pack_key);
        }
        Ok(packs)
    }
    #[cfg(any(test, feature = "qa"))]
    pub fn legacy_fixture(layout: Layout, net: Downloader) -> Self {
        let mut packs = Self::new(layout, net);
        packs.repository.distribution = None;
        packs
    }
    fn source(&self) -> Source<'_> {
        Source::new(self)
    }
    pub fn installed(&self) -> Result<Option<Manifest>> {
        if self.layout.client_reset_pending()? {
            return Ok(None);
        }
        storage::read_optional(&self.layout.client().join(".auram-manifest.json"))
    }
    pub async fn latest(&self) -> Result<PackTag> {
        self.source().discover(&Job::default()).await
    }
    pub async fn release(&self, name: Option<&str>, job: &Job) -> Result<PackTag> {
        match name {
            Some(name) => self.source().resolve(name, job).await,
            None => self.source().discover(job).await,
        }
    }
    pub async fn release_names(&self, job: &Job) -> Result<Vec<String>> {
        let mut releases = BTreeSet::new();
        let cache = self.layout.state("pack-release-tags.json");
        let source = self.source();
        let (catalog, tags) = tokio::join!(
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                distribution_source::latest(self, job)
            ),
            tokio::time::timeout(std::time::Duration::from_secs(10), source.tags(job)),
        );
        if let Ok(Ok(Some(catalog))) = &catalog {
            releases.insert(catalog.target.name.clone());
            releases.extend(
                catalog
                    .history
                    .iter()
                    .filter_map(|link| link.base.as_ref().map(|tag| tag.name.clone())),
            );
        }
        if let Ok(Ok(tags)) = &tags {
            releases.extend(tags.iter().cloned());
        } else if let Some(cached) = storage::read_optional::<Vec<String>>(&cache)? {
            releases.extend(cached);
        }
        if let Some(installed) = self.installed()? {
            releases.insert(installed.tag.name);
        }
        let mut names = releases
            .into_iter()
            .filter(|name| version(name).is_some())
            .collect::<Vec<_>>();
        if names.is_empty() {
            catalog??;
            tags??;
            bail!("No Auram release tags are available");
        }
        names.sort_by_cached_key(|name| std::cmp::Reverse(version(name)));
        if tags.is_ok_and(|result| result.is_ok()) {
            storage::write_json(&cache, &names)?;
        }
        Ok(names)
    }
    pub async fn release_versions(
        &self,
        tag: &PackTag,
        job: &Job,
    ) -> Result<crate::runtime::Versions> {
        let manifest = self.manifest(tag.clone(), job).await?;
        let path = self.file(&manifest, "mmc-pack.json", job).await?;
        crate::runtime::Versions::read_file(&path)
    }
    pub(crate) async fn server_baseline(
        &self,
        version: &str,
        commit: &str,
        job: &Job,
    ) -> Result<Manifest> {
        let tag = self.release(Some(version), job).await?;
        if !commit.is_empty() && tag.sha != commit {
            bail!("Deployed server commit disagrees with its pack tag");
        }
        let source = self.manifest(tag, job).await?;
        let config: crate::server::ServerConfig = toml::from_str(
            &tokio::fs::read_to_string(self.file(&source, "server_config.conf", job).await?)
                .await?,
        )?;
        config.manifest(&source)
    }
    pub async fn manifest(&self, tag: PackTag, job: &Job) -> Result<Manifest> {
        if let Some(catalog) = distribution_source::catalog(self, &tag, job).await? {
            return Ok(catalog.manifest());
        }
        let cache = self
            .layout
            .state(&format!("pack-server-source-1-{}.json", tag.sha));
        if let Some(value) = storage::read_optional::<Manifest>(&cache).ok().flatten() {
            if value.tag.sha == tag.sha && source::validate_inventory(&value).is_ok() {
                return Ok(value);
            }
        }
        job.progress("pack", "Reading pack file manifest", 0, 0);
        let manifest = self
            .source()
            .inventory(tag, &Selection::Server, job)
            .await?;
        storage::write_json(&cache, &manifest)?;
        Ok(manifest)
    }
    pub fn blob_path(&self, file: &PackFile) -> PathBuf {
        self.layout.root.join("cache/blobs").join(&file.sha)
    }
    fn signed_checksum(&self, manifest: &Manifest, path: &str, file: &PackFile) -> Option<String> {
        self.catalogs
            .lock()
            .unwrap()
            .get(&manifest.tag.sha)?
            .files
            .get(file.source.as_deref().unwrap_or(path))
            .filter(|entry| entry.sha == file.sha)
            .map(|entry| entry.sha256.clone())
    }
    pub fn download(&self, manifest: &Manifest, path: &str, file: &PackFile) -> Result<Download> {
        let url = self
            .repository
            .raw_url(&manifest.tag.sha, file.source.as_deref().unwrap_or(path))?;
        Ok(Download {
            label: Some(file.source.as_deref().unwrap_or(path).into()),
            url: url.into(),
            target: self.blob_path(file),
            size: Some(file.size),
            checksum: Checksum::GitBlob(file.sha.clone()),
        })
    }
    pub async fn file(&self, manifest: &Manifest, path: &str, job: &Job) -> Result<PathBuf> {
        let file = manifest
            .files
            .get(path)
            .with_context(|| format!("Pack is missing {path}"))?;
        let item = self.download(manifest, path, file)?;
        let sha256 = self.signed_checksum(manifest, path, file);
        job.check()?;
        if Downloader::valid(&item).await?
            && sha256.as_ref().is_none_or(|hash| {
                Checksum::Sha256(hash.clone())
                    .verify(&item.target)
                    .unwrap_or(false)
            })
        {
            return Ok(item.target);
        }
        self.reuse_owned(
            &self.layout.client(),
            self.installed()?.as_ref(),
            &item,
            job,
        )?;
        if Downloader::valid(&item).await?
            && sha256.as_ref().is_none_or(|hash| {
                Checksum::Sha256(hash.clone())
                    .verify(&item.target)
                    .unwrap_or(false)
            })
        {
            return Ok(item.target);
        }
        distribution_source::prepare(
            self,
            manifest,
            std::slice::from_ref(&item),
            None,
            false,
            job,
        )
        .await?;
        self.net.get(&item, job).await?;
        Ok(item.target)
    }
    pub(crate) async fn ensure_source_downloads(
        &self,
        manifest: &Manifest,
        downloads: Vec<Download>,
        baseline: Option<&Manifest>,
        job: &Job,
    ) -> Result<()> {
        if downloads.is_empty() {
            return Ok(());
        }
        distribution_source::prepare(self, manifest, &downloads, baseline, false, job).await?;
        self.net
            .many_named(downloads, job, "Verified pack source files")
            .await
    }
    fn reuse_owned(
        &self,
        root: &Path,
        old: Option<&Manifest>,
        download: &Download,
        job: &Job,
    ) -> Result<()> {
        let Checksum::GitBlob(sha) = &download.checksum else {
            return Ok(());
        };
        if let Some(old) = old {
            for (path, previous) in &old.files {
                job.check()?;
                if previous.sha == *sha {
                    let existing = storage::safe_join(root, path)?;
                    if existing.is_file() && download.checksum.verify(&existing)? {
                        storage::atomic_copy(&existing, &download.target)?;
                        break;
                    }
                }
            }
        }
        Ok(())
    }
    pub async fn client_manifest(&self, manifest: &Manifest, job: &Job) -> Result<Manifest> {
        let selection = self.source().selection(&manifest.tag, job).await?;
        let mut result = manifest.clone();
        result.policy = CLIENT_POLICY;
        result
            .files
            .retain(|path, _| selection.includes(path, false));
        if !result.files.contains_key("mmc-pack.json") {
            bail!("Pack manifest does not contain mmc-pack.json");
        }
        Ok(result)
    }
    pub async fn update(&self, repair: bool, job: &Job) -> Result<Manifest> {
        match self.update_required(repair, job, None).await {
            Ok(manifest) => Ok(manifest),
            Err(error) if !repair && crate::download::unavailable(&error) => {
                job.check()?;
                if let Some(installed) = self.installed()? {
                    job.progress(
                        "pack",
                        format!("Using installed pack; update service unavailable: {error}"),
                        0,
                        0,
                    );
                    Ok(installed)
                } else {
                    Err(error)
                }
            }
            Err(error) => Err(error),
        }
    }
    pub async fn prepare_installed(&self, job: &Job) -> Result<crate::startup::PackPreparation> {
        self.prepare_installed_with_timeout(job, std::time::Duration::from_secs(20))
            .await
    }
    pub async fn prepare_pinned(
        &self,
        tag: &PackTag,
        job: &Job,
    ) -> Result<crate::startup::PackPreparation> {
        let root = self.layout.client();
        self.recover_client().await?;
        if self
            .installed()?
            .is_none_or(|installed| installed.tag != *tag)
        {
            self.switch_release(tag.clone(), job).await?;
        } else if !client_synced(&root, tag)? {
            if let Err(error) = self
                .apply_client(ClientRequest::Pinned(tag.clone()), job, None)
                .await
            {
                job.check()?;
                if crate::download::unavailable(&error) {
                    return Ok(crate::startup::PackPreparation::offline(&tag.name, &error));
                }
                return Err(error);
            }
        }
        Ok(crate::startup::PackPreparation::ready(&tag.name))
    }
    pub async fn switch_release(&self, tag: PackTag, job: &Job) -> Result<Manifest> {
        self.apply_client(ClientRequest::Switch(tag), job, None)
            .await
    }
    async fn prepare_installed_with_timeout(
        &self,
        job: &Job,
        timeout: std::time::Duration,
    ) -> Result<crate::startup::PackPreparation> {
        use crate::startup::{PackPreparation, PackState};
        let root = self.layout.client();
        local_work::blocking(move || replacement::recover(&root)).await?;
        if self.installed()?.is_none() {
            return Ok(PackPreparation {
                state: PackState::NotInstalled,
                ..PackPreparation::default()
            });
        }
        match self.update_required(false, job, Some(timeout)).await {
            Ok(manifest) => Ok(PackPreparation::ready(&manifest.tag.name)),
            Err(error)
                if crate::download::unavailable(&error)
                    || error
                        .downcast_ref::<tokio::time::error::Elapsed>()
                        .is_some() =>
            {
                job.check()?;
                // A failed request must not leave a previous apply journal in the
                // way of the installed/offline path. Restoration uses real state.
                let layout = self.layout.clone();
                crate::local_work::blocking(move || {
                    storage::recover(&layout.client(), &layout.state("client-transaction"))
                })
                .await?;
                let installed = self
                    .installed()?
                    .context("No installed pack is available for offline launch")?;
                Ok(PackPreparation::offline(&installed.tag.name, &error))
            }
            Err(error) => Err(error),
        }
    }
    async fn update_required(
        &self,
        repair: bool,
        job: &Job,
        discovery_timeout: Option<std::time::Duration>,
    ) -> Result<Manifest> {
        let request = if repair {
            ClientRequest::Repair
        } else {
            ClientRequest::Latest
        };
        self.apply_client(request, job, discovery_timeout).await
    }
    async fn apply_client(
        &self,
        request: ClientRequest,
        job: &Job,
        discovery_timeout: Option<std::time::Duration>,
    ) -> Result<Manifest> {
        job.phase("pack-plan", "Read pack", false);
        job.detail("pack-plan", "Checking installation recovery state");
        self.recover_client().await?;
        let old = self.installed()?;
        let switching = matches!(request, ClientRequest::Switch(_));
        let repair = matches!(request, ClientRequest::Repair);
        let tag = match request {
            ClientRequest::Switch(tag) | ClientRequest::Pinned(tag) => tag,
            ClientRequest::Repair => old
                .as_ref()
                .context("Install the pack before repairing it")?
                .tag
                .clone(),
            ClientRequest::Latest => match discovery_timeout {
                Some(timeout) => tokio::time::timeout(timeout, self.source().discover(job))
                    .await
                    .context("Pack update service did not respond in time")??,
                None => self.source().discover(job).await?,
            },
        };
        let (desired, changed) = self
            .source()
            .client_target(tag, old.as_ref(), repair || switching, job)
            .await?;
        self.reconcile_plan(
            &self.layout.client(),
            &self.layout.state("client-transaction"),
            old.as_ref(),
            &desired,
            job,
            if switching {
                ReconcileScope::ClientVersion
            } else {
                ReconcileScope::Client
            },
            changed.as_ref(),
            ("pack-files", "pack-apply"),
        )
        .await
    }
    async fn recover_client(&self) -> Result<()> {
        let layout = self.layout.clone();
        local_work::blocking(move || {
            layout.resume_client_reset()?;
            replacement::recover(&layout.client())?;
            storage::recover(&layout.client(), &layout.state("client-transaction"))
        })
        .await
    }
    pub async fn force_reinstall(&self, job: &Job) -> Result<Manifest> {
        self.force_reinstall_selected(None, job).await
    }
    pub async fn force_reinstall_selected(
        &self,
        tag: Option<PackTag>,
        job: &Job,
    ) -> Result<Manifest> {
        job.check()?;
        job.phase("client-reset", "Delete client pack", false);
        job.progress(
            "client-reset",
            "Deleting the entire client pack, including local worlds and custom files",
            0,
            0,
        );
        let layout = self.layout.clone();
        // Cancellation is deferred once the persistent deletion intent is written.
        tokio::task::spawn_blocking(move || -> Result<()> {
            layout.begin_client_reset()?;
            layout.resume_client_reset()
        })
        .await??;
        job.check()?;
        match tag {
            Some(tag) => self.switch_release(tag, job).await,
            None => self.update(false, job).await,
        }
    }
    pub async fn reconcile(
        &self,
        root: &Path,
        transaction: &Path,
        old: Option<&Manifest>,
        desired: &Manifest,
        job: &Job,
        server: bool,
    ) -> Result<Manifest> {
        self.reconcile_plan(
            root,
            transaction,
            old,
            desired,
            job,
            if server {
                ReconcileScope::Server
            } else {
                ReconcileScope::Client
            },
            None,
            if server {
                ("server-files", "server-apply")
            } else {
                ("pack-files", "pack-apply")
            },
        )
        .await
    }
    pub async fn reconcile_server_runtime(
        &self,
        root: &Path,
        transaction: &Path,
        old: Option<&Manifest>,
        desired: &Manifest,
        job: &Job,
    ) -> Result<Manifest> {
        self.reconcile_plan(
            root,
            transaction,
            old,
            desired,
            job,
            ReconcileScope::Runtime,
            None,
            ("destination-files", "destination-apply"),
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn reconcile_plan(
        &self,
        root: &Path,
        transaction: &Path,
        old: Option<&Manifest>,
        desired: &Manifest,
        job: &Job,
        scope: ReconcileScope,
        touched: Option<&BTreeSet<String>>,
        phases: (&str, &str),
    ) -> Result<Manifest> {
        let server = matches!(scope, ReconcileScope::Server | ReconcileScope::Runtime);
        let recovered = self.recover_scoped_pack(root).await?;
        let recovered_baseline = if recovered {
            storage::read_optional::<Manifest>(&root.join(".auram-manifest.json"))?
        } else {
            None
        };
        let old = if recovered {
            recovered_baseline.as_ref()
        } else {
            old
        };
        job.phase(
            phases.0,
            if server { "Server files" } else { "Pack files" },
            true,
        );
        let packs = self.clone();
        let inspect_root = root.to_path_buf();
        let inspect_transaction = transaction.to_path_buf();
        let inspect_old = old.cloned();
        let inspect_desired = desired.clone();
        let inspect_job = job.clone();
        let inspect_touched = touched.cloned();
        let Reconciliation {
            manifest: mut next,
            downloads,
            changes,
            settings,
            backup,
        } = local_work::blocking(move || {
            packs.inspect_plan(
                &inspect_root,
                &inspect_transaction,
                inspect_old.as_ref(),
                &inspect_desired,
                &inspect_job,
                scope,
                inspect_touched.as_ref(),
            )
        })
        .await?;
        job.phase(
            phases.0,
            if server { "Server files" } else { "Pack files" },
            true,
        );
        let prepared = if matches!(scope, ReconcileScope::Runtime) {
            distribution_source::Prepared::Legacy
        } else {
            distribution_source::prepare(
                self,
                desired,
                &downloads,
                old,
                matches!(scope, ReconcileScope::ClientVersion),
                job,
            )
            .await?
        };
        let replace = !matches!(scope, ReconcileScope::ClientVersion)
            && prepared == distribution_source::Prepared::Sparse
            && old.is_none_or(|m| {
                m.tag.sha != desired.tag.sha || m.schema != 1 || m.policy != desired.policy
            });
        if replace {
            distribution_source::prepare_replacement(self, desired, root, old, server, job).await?;
            let replace_entry = |path: &str| {
                replacement::inside(path, server)
                    && (server || settings::Format::for_path(path).is_none())
            };
            next.files.retain(|path, _| !replace_entry(path));
            next.files.extend(
                desired
                    .files
                    .iter()
                    .filter(|(path, _)| replace_entry(path))
                    .map(|(p, f)| (p.clone(), f.clone())),
            );
        } else {
            self.net
                .many_named(
                    downloads,
                    job,
                    if server { "Server files" } else { "Pack files" },
                )
                .await?;
        }
        let mut overrides = if let Some(old) = old {
            self.merge_settings(root, old, &mut next, settings, &backup, job)
                .await?
        } else {
            settings::Overrides::new()
        };
        if replace {
            if !server {
                settings::preserve_config(root, &changes, &mut overrides)?;
            }
            job.phase(phases.1, "Replace pack folders", false);
            let root = root.to_owned();
            let desired = desired.clone();
            let committed = next.clone();
            let blob_root = self.layout.root.join("cache/blobs");
            let job = job.clone();
            local_work::blocking(move || {
                replacement::apply(
                    &root, &desired, &committed, &changes, &overrides, &blob_root, server, &job,
                )
            })
            .await?;
            return Ok(next);
        }
        job.phase(phases.1, "Apply files", false);
        job.progress("pack", "Staging verified files", 0, changes.len() as u64);
        // Apply executable bits to private staging copies, keeping cached blobs immutable.
        let staging = self.layout.state("pack-apply-staging");
        let staged_desired = desired.clone();
        let staged_job = job.clone();
        let mut changes = local_work::blocking(move || {
            if staging.exists() {
                fs::remove_dir_all(&staging)?;
            }
            let progress =
                local_work::Progress::new(&staged_job, "Staging verified files", changes.len());
            let mut staged_changes = local_work::map(&changes, |(path, source)| {
                staged_job.check()?;
                let source = if let Some(blob) = source {
                    if let Some(file) = staged_desired.files.get(path) {
                        let staged = storage::safe_join(&staging, path)?;
                        storage::atomic_copy(blob, &staged)?;
                        source::set_mode(&staged, &file.mode)?;
                        Some(staged)
                    } else {
                        Some(blob.clone())
                    }
                } else {
                    None
                };
                progress.complete();
                Ok((path.clone(), source))
            })?;
            for (path, bytes) in overrides {
                staged_job.check()?;
                let staged = storage::safe_join(&staging, &path)?;
                storage::atomic_write(&staged, &bytes)?;
                source::set_mode(&staged, &staged_desired.files[&path].mode)?;
                staged_changes.push((path, Some(staged)));
            }
            Ok(staged_changes)
        })
        .await?;
        job.check()?;
        job.progress("pack", "Applying verified files", 0, changes.len() as u64);
        let state = self.layout.state("pending-manifest.json");
        let apply_next = next.clone();
        let apply_root = root.to_path_buf();
        let apply_transaction = transaction.to_path_buf();
        // Cancellation is deferred during the ordered journaled apply/rollback phase.
        local_work::blocking(move || {
            storage::write_json(&state, &apply_next)?;
            changes.push((".auram-manifest.json".into(), Some(state)));
            storage::transact(&apply_root, &apply_transaction, &changes)
        })
        .await?;
        job.progress("pack", format!("Pack {} ready", desired.tag.name), 1, 1);
        job.complete_phase();
        Ok(next)
    }
    #[allow(clippy::too_many_arguments)]
    fn inspect_plan(
        &self,
        root: &Path,
        transaction: &Path,
        old: Option<&Manifest>,
        desired: &Manifest,
        job: &Job,
        scope: ReconcileScope,
        touched: Option<&BTreeSet<String>>,
    ) -> Result<Reconciliation> {
        let server = matches!(scope, ReconcileScope::Server | ReconcileScope::Runtime);
        source::validate_inventory(desired)?;
        storage::recover(root, transaction)?;
        let sync = !server
            && (old.is_none_or(|installed| installed.tag != desired.tag)
                || !client_synced(root, &desired.tag)?);
        let restore = |path: &str| match scope {
            ReconcileScope::Client => bundled_shader(path),
            ReconcileScope::ClientVersion => versioned_client_path(path),
            ReconcileScope::Server | ReconcileScope::Runtime => false,
        };
        let should_inspect = |path: &str| {
            touched.is_none_or(|paths| paths.contains(path))
                || (!server
                    && (restore(path)
                        || client_config(path)
                        || settings::Format::for_path(path).is_some())
                    && (sync
                        || old.and_then(|installed| installed.files.get(path))
                            != desired.files.get(path)))
        };
        let mut next = desired.clone();
        next.files.clear();
        let mut downloads = Vec::new();
        let mut changes = Vec::new();
        let mut settings = Vec::new();
        let backup = self.layout.root.join("backups").join(format!(
            "{}-{}",
            chrono::Utc::now().format("%Y%m%d-%H%M%S"),
            rand::random::<u32>()
        ));
        let obsolete = old
            .map(|old| {
                old.files
                    .iter()
                    .filter(|(path, _)| {
                        !desired.files.contains_key(*path)
                            && (!mutable(path, server) || restore(path))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let progress = local_work::Progress::new(
            job,
            if server {
                "Inspecting managed server files"
            } else {
                "Inspecting managed pack files"
            },
            desired.files.len() + obsolete.len(),
        );
        let inspected = local_work::map(
            &desired.files.iter().collect::<Vec<_>>(),
            |&(relative, file)| {
                let result = (|| -> Result<InspectedFile> {
                    job.check()?;
                    let mut part = InspectedFile::default();
                    let target = storage::safe_join(root, relative)?;
                    let setting = if !server && !restore(relative) {
                        settings::Format::for_path(relative)
                    } else {
                        None
                    };
                    let previous = old.and_then(|m| m.files.get(relative)).or_else(|| {
                        // On a case-insensitive filesystem a case-only rename is still owned.
                        old?.files.iter().find_map(|(path, file)| {
                            if path != relative
                                && source::normalized_path(path)
                                    == source::normalized_path(relative)
                                && storage::safe_join(root, path).ok().is_some_and(|owned| {
                                    same_file::is_same_file(&target, owned).unwrap_or(false)
                                })
                            {
                                Some(file)
                            } else {
                                None
                            }
                        })
                    });
                    if !should_inspect(relative) {
                        if let Some(previous) = previous {
                            part.baseline = Some((relative.clone(), previous.clone()));
                        }
                        return Ok(part);
                    }
                    let replaces_directory = target.is_dir()
                        && old.is_some_and(|m| {
                            m.files
                                .keys()
                                .any(|path| path.starts_with(&format!("{relative}/")))
                        });
                    if target.exists() && !replaces_directory {
                        let valid =
                            Checksum::GitBlob(file.sha.clone()).verify(&target)?
                                && self.signed_checksum(desired, relative, file).is_none_or(
                                    |hash| Checksum::Sha256(hash).verify(&target).unwrap_or(false),
                                );
                        let case_rename = previous.is_some()
                            && old.is_some_and(|m| !m.files.contains_key(relative));
                        if valid && source::mode_matches(&target, &file.mode)? && !case_rename {
                            if setting.is_some()
                                && !Downloader::valid_local(
                                    &self.download(desired, relative, file)?,
                                )?
                            {
                                storage::atomic_copy(&target, &self.blob_path(file))?;
                            }
                            part.baseline = Some((relative.clone(), file.clone()));
                            return Ok(part);
                        }
                        let previous_valid = previous.is_some_and(|previous| {
                            if previous.sha == file.sha {
                                valid
                            } else {
                                Checksum::GitBlob(previous.sha.clone())
                                    .verify(&target)
                                    .unwrap_or(false)
                            }
                        });
                        let modified_server_config = server
                            && ["config/", "defaultconfigs/"]
                                .iter()
                                .any(|prefix| relative.starts_with(prefix))
                            && !previous_valid;
                        if let (Some(format), Some(previous)) = (setting, previous) {
                            if !previous_valid {
                                part.baseline = Some((relative.clone(), file.clone()));
                                if previous.sha != file.sha {
                                    part.setting = Some(settings::Pending {
                                        path: relative.clone(),
                                        previous: previous.clone(),
                                        format,
                                    });
                                    part.download = Some(self.download(desired, relative, file)?);
                                }
                                return Ok(part);
                            }
                        } else if modified_server_config
                            || (matches!(scope, ReconcileScope::Client)
                                && previous.is_none()
                                && shader_archive(relative))
                            || (!restore(relative)
                                && (mutable(relative, server)
                                    || (previous.is_none() && old.is_some())))
                        {
                            if let Some(previous) = previous {
                                part.baseline = Some((relative.clone(), previous.clone()));
                            }
                            return Ok(part);
                        }
                        if !previous_valid {
                            storage::atomic_copy(&target, &storage::safe_join(&backup, relative)?)?;
                        }
                    }
                    let download = self.download(desired, relative, file)?;
                    // A rename can reuse a verified old managed file even after the blob cache was evicted.
                    if !Downloader::valid_local(&download)? {
                        self.reuse_owned(root, old, &download, job)?;
                    }
                    part.download = Some(download);
                    part.change = Some((relative.clone(), Some(self.blob_path(file))));
                    part.baseline = Some((relative.clone(), file.clone()));
                    Ok(part)
                })();
                if result.is_ok() {
                    progress.complete();
                }
                result
            },
        )?;
        for part in inspected {
            if let Some((path, file)) = part.baseline {
                next.files.insert(path, file);
            }
            downloads.extend(part.download);
            changes.extend(part.change);
            settings.extend(part.setting);
        }
        let removed = local_work::map(&obsolete, |&(relative, file)| {
            job.check()?;
            let mut part = InspectedFile::default();
            if !should_inspect(relative) {
                part.baseline = Some((relative.clone(), file.clone()));
            } else {
                let target = storage::safe_join(root, relative)?;
                if target.exists() {
                    let valid = Checksum::GitBlob(file.sha.clone()).verify(&target)?;
                    let preserve = server
                        && ["config/", "defaultconfigs/"]
                            .iter()
                            .any(|prefix| relative.starts_with(prefix))
                        && !valid;
                    if !preserve {
                        if !valid {
                            storage::atomic_copy(&target, &storage::safe_join(&backup, relative)?)?;
                        }
                        part.change = Some((relative.clone(), None));
                    }
                }
            }
            progress.complete();
            Ok(part)
        })?;
        for part in removed {
            if let Some((path, file)) = part.baseline {
                next.files.insert(path, file);
            }
            changes.extend(part.change);
        }
        if !server && old.is_some_and(|old| old.tag != desired.tag) {
            self.plan_world_configs(root, desired, job, &mut downloads, &mut changes)?;
        }
        if sync {
            let marker = self.layout.state("pending-client-sync");
            storage::atomic_write(&marker, desired.tag.sha.as_bytes())?;
            changes.push((CLIENT_SYNC.into(), Some(marker)));
        }
        Ok(Reconciliation {
            manifest: next,
            downloads,
            changes,
            settings,
            backup,
        })
    }
}
pub(crate) fn version(raw: &str) -> Option<semver::Version> {
    let raw = raw.trim_start_matches('v');
    let mut components = raw.split('-').next()?.split('.').count();
    let mut value = raw.to_owned();
    while components < 3 {
        let at = value.find('-').unwrap_or(value.len());
        value.insert_str(at, ".0");
        components += 1;
    }
    semver::Version::parse(&value).ok()
}
fn bundled_shader(path: &str) -> bool {
    (path.starts_with("minecraft/shaderpacks/") && path.contains("/shaders/"))
        || shader_archive(path)
}
fn shader_archive(path: &str) -> bool {
    path.starts_with("minecraft/shaderpacks/") && path.to_ascii_lowercase().ends_with(".zip")
}
fn client_config(path: &str) -> bool {
    path.starts_with("minecraft/config/") || path.starts_with("minecraft/defaultconfigs/")
}
fn versioned_client_path(path: &str) -> bool {
    let path = path.strip_prefix("minecraft/").unwrap_or(path);
    [
        "mods/",
        "config/",
        "defaultconfigs/",
        "shaderpacks/",
        "scripts/",
        "kubejs/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}
fn runtime_or_userdata(path: &str) -> bool {
    let path = path.strip_prefix("minecraft/").unwrap_or("");
    [
        "assets/",
        "libraries/",
        "versions/",
        "natives/",
        "saves/",
        "screenshots/",
        "backups/",
        "logs/",
        "crash-reports/",
        "cache/",
        "lib/",
        "data/",
        "mod_data/",
        ".mixin.out/",
        "usercache.json",
        "usernamecache.json",
        "journeymap/data/",
        "Distant_Horizons_server_data/",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
}
pub fn mutable(path: &str, server: bool) -> bool {
    let path = path.strip_prefix("minecraft/").unwrap_or(path);
    if server {
        return [
            "world/",
            "world_nether/",
            "world_the_end/",
            "server.properties",
            "ops.json",
            "whitelist.json",
            "banned-ips.json",
            "banned-players.json",
            "eula.txt",
            "user_jvm_args.txt",
        ]
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(prefix));
    }
    [
        "options.txt",
        "servers.dat",
        "servers.dat_old",
        "shaderpacks/",
        "resourcepacks/",
        "journeymap/data/",
        "config/jei/jei-client.ini",
        "config/embeddium-options.json",
        "config/oculus.properties",
    ]
    .iter()
    .any(|prefix| path == *prefix || path.starts_with(prefix))
        || runtime_or_userdata(&format!("minecraft/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::Digest;
    fn file(bytes: &[u8]) -> PackFile {
        let mut hash = sha1::Sha1::new();
        hash.update(format!("blob {}\0", bytes.len()));
        hash.update(bytes);
        PackFile {
            sha: hex::encode(hash.finalize()),
            size: bytes.len() as u64,
            mode: regular_mode(),
            source: None,
        }
    }
    #[test]
    fn version_sort_is_semantic() {
        assert!(version("1.0.10") > version("1.0.9"));
        assert!(version("v1.2") > version("1.1.99"));
        assert!(version("1.0.0") > version("1.0.0-beta"));
    }
    #[tokio::test]
    async fn world_configs_reapply_to_every_save_only_on_version_changes() {
        let temp = tempfile::tempdir().unwrap();
        let layout = Layout::new(temp.path().into()).unwrap();
        let packs = Packs::legacy_fixture(layout.clone(), Downloader::new(&layout).unwrap());
        let template = file(b"released");
        storage::atomic_write(&packs.blob_path(&template), b"released").unwrap();
        let game = layout.game();
        for (path, bytes) in [
            (
                "saves/first/serverconfig/nested/settings.toml",
                b"modified".as_slice(),
            ),
            ("saves/first/serverconfig/local.toml", b"local"),
            ("saves/first/level.dat", b"first world"),
            ("saves/second/level.dat", b"second world"),
        ] {
            storage::atomic_write(&game.join(path), bytes).unwrap();
        }
        let mut desired = Manifest {
            schema: 1,
            policy: CLIENT_POLICY,
            tag: PackTag {
                name: "1".into(),
                sha: "one".into(),
            },
            files: BTreeMap::from([(
                "minecraft/defaultconfigs/nested/settings.toml".into(),
                template.clone(),
            )]),
        };
        let root = layout.client();
        let tx = layout.state("tx");
        let job = Job::default();
        let installed = packs
            .reconcile(&root, &tx, None, &desired, &job, false)
            .await
            .unwrap();
        let first = game.join("saves/first/serverconfig/nested/settings.toml");
        let second = game.join("saves/second/serverconfig/nested/settings.toml");
        assert_eq!(fs::read(&first).unwrap(), b"modified");
        assert!(!second.exists());
        fs::remove_file(packs.blob_path(&template)).unwrap();
        desired.tag = PackTag {
            name: "2".into(),
            sha: "two".into(),
        };
        let installed = packs
            .reconcile_plan(
                &root,
                &tx,
                Some(&installed),
                &desired,
                &job,
                ReconcileScope::Client,
                Some(&BTreeSet::new()),
                ("pack-files", "pack-apply"),
            )
            .await
            .unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"released");
        assert_eq!(fs::read(&second).unwrap(), b"released");
        assert_eq!(
            fs::read(game.join("saves/first/serverconfig/local.toml")).unwrap(),
            b"local"
        );
        assert_eq!(
            fs::read(game.join("saves/first/level.dat")).unwrap(),
            b"first world"
        );
        assert_eq!(
            fs::read(game.join("saves/second/level.dat")).unwrap(),
            b"second world"
        );
        assert_eq!(installed.files, desired.files);
        storage::atomic_write(&first, b"edited after update").unwrap();
        packs
            .reconcile(&root, &tx, Some(&installed), &desired, &job, false)
            .await
            .unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"edited after update");
    }
    #[tokio::test]
    async fn update_reuses_blobs_and_preserves_worlds_and_unknown_files() {
        let temp = tempfile::tempdir().unwrap();
        let layout = Layout::new(temp.path().into()).unwrap();
        let packs = Packs::legacy_fixture(layout.clone(), Downloader::new(&layout).unwrap());
        let old_file = file(b"old");
        let new_file = file(b"new");
        storage::atomic_write(&packs.blob_path(&new_file), b"new").unwrap();
        storage::atomic_write(&layout.client().join("minecraft/mods/a.jar"), b"old").unwrap();
        storage::atomic_write(&layout.game().join("saves/world/level.dat"), b"world").unwrap();
        storage::atomic_write(&layout.game().join("mods/custom.jar"), b"custom").unwrap();
        storage::atomic_write(&layout.runtime().join("assets/objects/unchanged"), b"asset")
            .unwrap();
        let old = Manifest {
            schema: 1,
            policy: 0,
            tag: PackTag {
                name: "1".into(),
                sha: "one".into(),
            },
            files: BTreeMap::from([("minecraft/mods/a.jar".into(), old_file)]),
        };
        let desired = Manifest {
            schema: 1,
            policy: 0,
            tag: PackTag {
                name: "2".into(),
                sha: "two".into(),
            },
            files: BTreeMap::from([("minecraft/mods/a.jar".into(), new_file)]),
        };
        packs
            .reconcile(
                &layout.client(),
                &layout.state("tx"),
                Some(&old),
                &desired,
                &Job::default(),
                false,
            )
            .await
            .unwrap();
        assert_eq!(fs::read(layout.game().join("mods/a.jar")).unwrap(), b"new");
        assert!(layout.game().join("saves/world/level.dat").exists());
        assert!(layout.game().join("mods/custom.jar").exists());
        assert_eq!(
            fs::read(layout.runtime().join("assets/objects/unchanged")).unwrap(),
            b"asset"
        );
    }
    #[tokio::test]
    async fn failed_or_cancelled_parallel_inspection_never_activates_partial_changes() {
        let temp = tempfile::tempdir().unwrap();
        let layout = Layout::new(temp.path().into()).unwrap();
        let packs = Packs::legacy_fixture(layout.clone(), Downloader::new(&layout).unwrap());
        let original = file(b"original");
        let updated = file(b"updated");
        storage::atomic_write(&packs.blob_path(&updated), b"updated").unwrap();
        storage::atomic_write(&layout.server().join("mods/a.jar"), b"original").unwrap();
        storage::atomic_write(&layout.server().join("mods/b.jar/user-file"), b"keep").unwrap();
        let old = Manifest {
            schema: 1,
            policy: 0,
            tag: PackTag {
                name: "old".into(),
                sha: "old".into(),
            },
            files: BTreeMap::from([("mods/a.jar".into(), original)]),
        };
        storage::write_json(&layout.server().join(".auram-manifest.json"), &old).unwrap();
        let marker = fs::read(layout.server().join(".auram-manifest.json")).unwrap();
        let desired = Manifest {
            files: BTreeMap::from([
                ("mods/a.jar".into(), updated.clone()),
                ("mods/b.jar".into(), updated),
            ]),
            ..old.clone()
        };
        assert!(packs
            .reconcile(
                &layout.server(),
                &layout.state("server-tx"),
                Some(&old),
                &desired,
                &Job::default(),
                true
            )
            .await
            .is_err());
        let cancelled = Job::default();
        cancelled.cancel.cancel();
        assert!(packs
            .reconcile(
                &layout.server(),
                &layout.state("server-tx"),
                Some(&old),
                &desired,
                &cancelled,
                true
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("cancelled"));
        assert_eq!(
            fs::read(layout.server().join("mods/a.jar")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::read(layout.server().join("mods/b.jar/user-file")).unwrap(),
            b"keep"
        );
        assert_eq!(
            fs::read(layout.server().join(".auram-manifest.json")).unwrap(),
            marker
        );
    }
    #[tokio::test]
    async fn server_updates_preserve_locally_modified_configuration() {
        let temp = tempfile::tempdir().unwrap();
        let layout = Layout::new(temp.path().into()).unwrap();
        let packs = Packs::legacy_fixture(layout.clone(), Downloader::new(&layout).unwrap());
        let original = file(b"original");
        let updated = file(b"pack-update");
        storage::atomic_write(&packs.blob_path(&updated), b"pack-update").unwrap();
        storage::atomic_write(
            &layout.server().join("config/settings.toml"),
            b"my-settings",
        )
        .unwrap();
        let old = Manifest {
            schema: 1,
            policy: 0,
            tag: PackTag {
                name: "old".into(),
                sha: "old".into(),
            },
            files: BTreeMap::from([("config/settings.toml".into(), original)]),
        };
        let desired = Manifest {
            schema: 1,
            policy: 0,
            tag: PackTag {
                name: "new".into(),
                sha: "new".into(),
            },
            files: BTreeMap::from([("config/settings.toml".into(), updated)]),
        };
        packs
            .reconcile(
                &layout.server(),
                &layout.state("server-tx"),
                Some(&old),
                &desired,
                &Job::default(),
                true,
            )
            .await
            .unwrap();
        assert_eq!(
            fs::read(layout.server().join("config/settings.toml")).unwrap(),
            b"my-settings"
        );
    }
}
