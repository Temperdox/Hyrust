//! One set of operations, two implementations: a local library opened from
//! disk, or a daemon reached over the API. Commands only ever see the trait.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use hyrust_api_types::{
    AccessKeyInfo, AutocompleteHit, CreateJobBody, CreateKeyBody, DownloadersInfo,
    DuplicatesResponse, FileDetail, FileSummary, GugInfo, ImportBody, ImportDownloadersResponse,
    ImportSummary, JobInfo, JobItemInfo, JobItemsResponse, LibraryStats, PurgeReport,
    RebuildResponse, SearchRequest, SearchResponse, ServiceInfo, SimilarHit, SubscriptionBody,
    SubscriptionInfo, TagEditBody, UploadQuery,
};
use hyrust_client::Client;
use hyrust_core::{Permission, Tag};
use hyrust_library::{ImportOptions, Library, TagEdit};
use hyrust_media::ThumbnailOptions;

pub struct CliImportOptions {
    pub tags: Vec<String>,
    pub tag_service: Option<String>,
    pub thumbnails: Option<ThumbnailOptions>,
    pub phash: bool,
    pub archived: bool,
    pub allow_deleted: bool,
    pub batch: usize,
    pub server_paths: bool,
}

pub type ImportProgress<'a> = &'a mut dyn FnMut(&Path, Option<&str>);

pub trait Backend {
    fn describe(&self) -> String;
    fn stats(&self) -> Result<LibraryStats>;
    fn services(&self) -> Result<Vec<ServiceInfo>>;
    fn search(&self, req: &SearchRequest) -> Result<SearchResponse>;
    fn summaries(&self, ids: &[u32]) -> Result<Vec<FileSummary>>;
    fn detail(&self, reference: &str) -> Result<FileDetail>;
    fn autocomplete(
        &self,
        prefix: &str,
        service: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AutocompleteHit>>;
    fn edit_tags(&self, reference: &str, body: &TagEditBody) -> Result<u64>;
    fn set_inbox(&self, refs: &[String], in_inbox: bool) -> Result<u64>;
    fn trash(&self, refs: &[String], reason: Option<&str>) -> Result<u64>;
    fn restore(&self, refs: &[String]) -> Result<u64>;
    fn purge(&self, refs: &[String]) -> Result<PurgeReport>;
    /// Remove files as if never imported (any domain, no deletion record).
    fn discard(&self, refs: &[String]) -> Result<PurgeReport>;
    fn similar(&self, reference: &str, distance: u32, limit: usize) -> Result<Vec<SimilarHit>>;
    fn duplicates(&self, distance: u32, limit: usize) -> Result<DuplicatesResponse>;
    /// Import files from this machine.
    fn import_files(
        &self,
        files: &[PathBuf],
        opts: &CliImportOptions,
        progress: ImportProgress<'_>,
    ) -> Result<ImportSummary>;
    /// Import paths as seen by the daemon (remote) or this machine (local).
    fn import_server_paths(
        &self,
        paths: &[PathBuf],
        opts: &CliImportOptions,
    ) -> Result<ImportSummary>;
    fn access_keys(&self) -> Result<Vec<AccessKeyInfo>>;
    fn create_key(
        &self,
        name: &str,
        permissions: &[String],
        role: hyrust_core::Role,
    ) -> Result<String>;
    fn revoke_key(&self, key: &str) -> Result<bool>;
    fn rebuild_index(&self) -> Result<RebuildResponse>;

    // Background jobs. Local mode runs a job to completion before returning
    // from `create_job`; remote mode queues it on the daemon.
    fn jobs(&self) -> Result<Vec<JobInfo>>;
    fn job(&self, id: u64) -> Result<JobInfo>;
    fn job_items(
        &self,
        id: u64,
        offset: u32,
        limit: usize,
        status: Option<&str>,
    ) -> Result<JobItemsResponse>;
    /// `action` is `pause`, `resume` or `cancel`.
    fn job_action(&self, id: u64, action: &str) -> Result<JobInfo>;
    fn delete_job(&self, id: u64) -> Result<bool>;
    fn create_job(
        &self,
        body: &CreateJobBody,
        progress: &mut dyn FnMut(&JobInfo),
    ) -> Result<JobInfo>;
    fn downloaders(&self) -> Result<DownloadersInfo>;
    fn import_downloaders(&self, json: &str) -> Result<ImportDownloadersResponse>;

    // Subscriptions. Local mode edits the records only; checks run when a
    // daemon is up.
    fn subscriptions(&self) -> Result<Vec<SubscriptionInfo>>;
    fn create_subscription(&self, body: &SubscriptionBody) -> Result<SubscriptionInfo>;
    fn delete_subscription(&self, id: u64) -> Result<bool>;
    /// `run`, `pause` or `resume`.
    fn subscription_action(&self, id: u64, action: &str) -> Result<SubscriptionInfo>;
}

fn parse_permissions(raw: &[String]) -> Result<Vec<Permission>> {
    if raw.is_empty() || raw.iter().any(|p| p == "all") {
        return Ok(Permission::ALL.to_vec());
    }
    raw.iter()
        .map(|p| {
            Permission::parse(p).ok_or_else(|| {
                anyhow!("unknown permission {p:?}; see `hyrust api-key permissions`")
            })
        })
        .collect()
}

fn parse_tags(raw: &[String]) -> Result<Vec<Tag>> {
    Ok(raw
        .iter()
        .map(|t| Tag::parse(t))
        .collect::<std::result::Result<_, _>>()?)
}

// Local

pub struct LocalBackend {
    lib: std::sync::Arc<Library>,
}

impl LocalBackend {
    pub fn open(root: &Path) -> Result<Self> {
        Ok(Self {
            lib: std::sync::Arc::new(Library::open(root)?),
        })
    }

    fn ids(&self, refs: &[String]) -> Result<Vec<hyrust_core::FileId>> {
        Ok(self.lib.resolve_files(refs)?)
    }

    fn import_options(&self, opts: &CliImportOptions) -> Result<ImportOptions> {
        Ok(ImportOptions {
            tag_service: opts
                .tag_service
                .as_deref()
                .map(|s| self.lib.resolve_service(s).map(|s| s.id))
                .transpose()?,
            tags: parse_tags(&opts.tags)?,
            thumbnails: opts.thumbnails,
            phash: opts.phash,
            archived: opts.archived,
            allow_deleted: opts.allow_deleted,
        })
    }
}

impl Backend for LocalBackend {
    fn describe(&self) -> String {
        format!("local library at {}", self.lib.root().display())
    }

    fn stats(&self) -> Result<LibraryStats> {
        Ok(self.lib.stats()?)
    }

    fn services(&self) -> Result<Vec<ServiceInfo>> {
        Ok(self.lib.services()?.iter().map(ServiceInfo::from).collect())
    }

    fn search(&self, req: &SearchRequest) -> Result<SearchResponse> {
        let result = self.lib.search(req)?;
        let files = self.lib.summaries(&result.ids)?;
        Ok(SearchResponse { result, files })
    }

    fn summaries(&self, ids: &[u32]) -> Result<Vec<FileSummary>> {
        Ok(self.lib.summaries(ids)?)
    }

    fn detail(&self, reference: &str) -> Result<FileDetail> {
        let id = self.lib.resolve_file(reference)?;
        self.lib
            .detail(id)?
            .ok_or_else(|| anyhow!("no such file {reference}"))
    }

    fn autocomplete(
        &self,
        prefix: &str,
        service: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AutocompleteHit>> {
        let service = service
            .map(|s| self.lib.resolve_service(s).map(|s| s.id))
            .transpose()?;
        Ok(self
            .lib
            .autocomplete(service, prefix, limit, true)?
            .into_iter()
            .map(|e| AutocompleteHit {
                tag: e.tag.to_string(),
                count: e.count,
            })
            .collect())
    }

    fn edit_tags(&self, reference: &str, body: &TagEditBody) -> Result<u64> {
        let id = self.lib.resolve_file(reference)?;
        let service = match &body.service {
            Some(s) => self.lib.resolve_service(s)?.id,
            None => self.lib.default_tag_service()?.id,
        };
        let edit = TagEdit {
            add: parse_tags(&body.add)?,
            remove: parse_tags(&body.remove)?,
        };
        Ok(self.lib.edit_tags(id, service, &edit)?)
    }

    fn set_inbox(&self, refs: &[String], in_inbox: bool) -> Result<u64> {
        let ids = self.ids(refs)?;
        self.lib.set_inbox(&ids, in_inbox)?;
        Ok(ids.len() as u64)
    }

    fn trash(&self, refs: &[String], reason: Option<&str>) -> Result<u64> {
        Ok(self.lib.trash(&self.ids(refs)?, reason)?)
    }

    fn restore(&self, refs: &[String]) -> Result<u64> {
        Ok(self.lib.restore(&self.ids(refs)?)?)
    }

    fn purge(&self, refs: &[String]) -> Result<PurgeReport> {
        Ok(self.lib.purge(&self.ids(refs)?)?)
    }

    fn discard(&self, refs: &[String]) -> Result<PurgeReport> {
        Ok(self.lib.discard(&self.ids(refs)?)?)
    }

    fn similar(&self, reference: &str, distance: u32, limit: usize) -> Result<Vec<SimilarHit>> {
        let id = self.lib.resolve_file(reference)?;
        Ok(self.lib.similar(id, distance, limit)?)
    }

    fn duplicates(&self, distance: u32, limit: usize) -> Result<DuplicatesResponse> {
        Ok(self.lib.duplicate_pairs(distance, limit)?)
    }

    fn import_files(
        &self,
        files: &[PathBuf],
        opts: &CliImportOptions,
        progress: ImportProgress<'_>,
    ) -> Result<ImportSummary> {
        let lib_opts = self.import_options(opts)?;
        Ok(self
            .lib
            .import_paths(files, &lib_opts, opts.batch, &mut |path, r| {
                progress(path, r.err().map(|e| e.to_string()).as_deref());
            })?)
    }

    fn import_server_paths(
        &self,
        paths: &[PathBuf],
        opts: &CliImportOptions,
    ) -> Result<ImportSummary> {
        let files = Library::collect_paths(paths)?;
        self.import_files(&files, opts, &mut |_, _| {})
    }

    fn access_keys(&self) -> Result<Vec<AccessKeyInfo>> {
        Ok(self.lib.access_keys()?)
    }

    fn create_key(
        &self,
        name: &str,
        permissions: &[String],
        role: hyrust_core::Role,
    ) -> Result<String> {
        Ok(self
            .lib
            .create_access_key(name, &parse_permissions(permissions)?, role)?)
    }

    fn revoke_key(&self, key: &str) -> Result<bool> {
        Ok(self.lib.revoke_access_key(key)?)
    }

    fn rebuild_index(&self) -> Result<RebuildResponse> {
        let r = self.lib.rebuild_index()?;
        Ok(RebuildResponse {
            events_replayed: r.events_replayed,
            tag_bitmaps: r.tag_bitmaps_written,
            deleted_tag_bitmaps: r.deleted_tag_bitmaps_written,
            file_tag_lists: r.file_tag_lists_written,
            domain_bitmaps: r.domain_bitmaps_written,
            files_indexed: r.files_indexed,
            elapsed_ms: r.elapsed_ms as u64,
        })
    }

    fn jobs(&self) -> Result<Vec<JobInfo>> {
        Ok(self.lib.jobs()?.iter().map(JobInfo::from).collect())
    }

    fn job(&self, id: u64) -> Result<JobInfo> {
        Ok(JobInfo::from(&self.lib.job(id)?))
    }

    fn job_items(
        &self,
        id: u64,
        offset: u32,
        limit: usize,
        status: Option<&str>,
    ) -> Result<JobItemsResponse> {
        let job = self.lib.job(id)?;
        let want = status.map(parse_item_status).transpose()?;
        let rows = match want {
            None => self.lib.job_items(id, offset, limit)?,
            Some(st) => self
                .lib
                .job_items(id, 0, job.total as usize)?
                .into_iter()
                .filter(|(_, it)| it.status == st)
                .skip(offset as usize)
                .take(limit)
                .collect(),
        };
        Ok(JobItemsResponse {
            items: rows
                .into_iter()
                .map(|(index, it)| JobItemInfo {
                    index,
                    source: it.source,
                    status: it.status,
                    note: it.note,
                    file_id: it.file_id,
                    attempts: it.attempts,
                    updated_ms: it.updated_ms,
                })
                .collect(),
            total: job.total,
        })
    }

    fn job_action(&self, id: u64, action: &str) -> Result<JobInfo> {
        use hyrust_core::JobState as S;
        let job = self.lib.job(id)?;
        let next = match (action, job.state) {
            ("pause", S::Queued) => S::Paused,
            ("resume", S::Paused | S::Failed) => S::Queued,
            ("cancel", S::Queued | S::Paused) => S::Cancelled,
            (a @ ("pause" | "resume" | "cancel"), st) => {
                return Err(anyhow!(
                    "job {id} is {st:?}; cannot {a} (no daemon is running it)"
                ));
            }
            (a, _) => return Err(anyhow!("unknown action {a:?}")),
        };
        Ok(JobInfo::from(&self.lib.update_job(id, |r| {
            r.state = next;
            if next == S::Queued {
                r.error = None;
            }
        })?))
    }

    fn delete_job(&self, id: u64) -> Result<bool> {
        Ok(self.lib.delete_job(id)?)
    }

    fn create_job(
        &self,
        body: &CreateJobBody,
        progress: &mut dyn FnMut(&JobInfo),
    ) -> Result<JobInfo> {
        let sources: Vec<String> = match body.kind {
            hyrust_core::JobKind::Subscription => {
                return Err(anyhow!(
                    "subscription checks are queued by the daemon's scheduler"
                ));
            }
            hyrust_core::JobKind::RecoverFiles => {
                return Err(anyhow!("file recovery is started from settings, with the daemon running"));
            }
            hyrust_core::JobKind::Gallery => vec![String::new()],
            hyrust_core::JobKind::ImportUrls => body
                .urls
                .iter()
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty())
                .collect(),
            hyrust_core::JobKind::ImportPaths => Library::collect_paths(&body.paths)?
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        };
        if sources.is_empty() {
            return Err(anyhow!("nothing to do: no urls or files"));
        }
        let name = body.name.clone().unwrap_or_else(|| "cli".into());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let lib = std::sync::Arc::clone(&self.lib);
        let params = body.params.clone();
        let kind = body.kind;
        let fetcher =
            std::sync::Arc::new(hyrust_net::Fetcher::new(hyrust_net::NetConfig::default())?);
        let downloaders = hyrust_jobs::Runner::load_downloaders(&lib);
        let final_job = rt.block_on(async move {
            let runner = hyrust_jobs::Runner::with_downloaders(
                std::sync::Arc::clone(&lib),
                fetcher,
                1,
                downloaders,
            );
            let handle = runner.start();
            let sources = if kind == hyrust_core::JobKind::Gallery {
                Vec::new()
            } else {
                sources
            };
            let job = runner.create(kind, &name, &params, sources).await?;
            loop {
                let l = std::sync::Arc::clone(&lib);
                let id = job.id;
                let rec = tokio::task::spawn_blocking(move || l.job(id)).await??;
                let info = JobInfo::from(&rec);
                progress(&info);
                if rec.state.is_final() {
                    handle.abort();
                    return Ok::<_, anyhow::Error>(info);
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        })?;
        Ok(final_job)
    }

    fn downloaders(&self) -> Result<DownloadersInfo> {
        Ok(downloaders_info(&hyrust_jobs::Runner::load_downloaders(
            &self.lib,
        )))
    }

    fn subscriptions(&self) -> Result<Vec<SubscriptionInfo>> {
        Ok(self.lib.subscriptions()?)
    }

    fn create_subscription(&self, body: &SubscriptionBody) -> Result<SubscriptionInfo> {
        let set = hyrust_jobs::Runner::load_downloaders(&self.lib);
        if set.gug_by_name(body.gug.trim()).is_none() {
            return Err(anyhow!(
                "no gallery url generator named {:?}",
                body.gug.trim()
            ));
        }
        Ok(self.lib.create_subscription(body)?)
    }

    fn delete_subscription(&self, id: u64) -> Result<bool> {
        Ok(self.lib.delete_subscription(id)?)
    }

    fn subscription_action(&self, id: u64, action: &str) -> Result<SubscriptionInfo> {
        let now = hyrust_core::now_ms();
        Ok(match action {
            "run" => self.lib.modify_subscription(id, |s| {
                for q in &mut s.queries {
                    q.next_check_ms = Some(now);
                }
            })?,
            "pause" => self.lib.modify_subscription(id, |s| s.paused = true)?,
            "resume" => self.lib.modify_subscription(id, |s| s.paused = false)?,
            other => return Err(anyhow!("unknown action {other:?}")),
        })
    }

    fn import_downloaders(&self, json: &str) -> Result<ImportDownloadersResponse> {
        let value: serde_json::Value = serde_json::from_str(json)?;
        let mut set = hyrust_jobs::Runner::load_downloaders(&self.lib);
        let imported = set.import_hydrus_json(&value)?;
        self.lib.add_downloader_import(json)?;
        Ok(ImportDownloadersResponse {
            imported: imported as u32,
            downloaders: downloaders_info(&set),
        })
    }
}

fn downloaders_info(set: &hyrust_downloader::DownloaderSet) -> DownloadersInfo {
    let s = set.summary();
    DownloadersInfo {
        url_classes: s.url_classes as u32,
        parsers: s.parsers as u32,
        gugs: s
            .gugs
            .into_iter()
            .map(|g| GugInfo {
                key: g.key,
                name: g.name,
                initial_search_text: g.initial_search_text,
                example_search_text: g.example_search_text,
                example_url: g.example_url,
                functional: g.functional,
            })
            .collect(),
    }
}

fn parse_item_status(s: &str) -> Result<hyrust_core::JobItemStatus> {
    use hyrust_core::JobItemStatus as S;
    Ok(match s {
        "pending" => S::Pending,
        "working" => S::Working,
        "done" => S::Done,
        "skipped" => S::Skipped,
        "failed" => S::Failed,
        other => return Err(anyhow!("unknown item status {other:?}")),
    })
}

// Remote

pub struct RemoteBackend {
    client: Client,
}

impl RemoteBackend {
    pub fn connect(server: &str, key: Option<&str>) -> Result<Self> {
        let client = Client::new(server, key)?
            .with_agent(&format!("hyrust-cli/{}", hyrust_core::VERSION));
        // Fail early with a clear message rather than on the first command.
        client.version()?;
        Ok(Self { client })
    }

    fn ids(&self, refs: &[String]) -> Result<Vec<u32>> {
        Ok(self.client.resolve_all(refs)?)
    }
}

impl Backend for RemoteBackend {
    fn describe(&self) -> String {
        format!("daemon at {}", self.client.server())
    }

    fn stats(&self) -> Result<LibraryStats> {
        Ok(self.client.stats()?)
    }

    fn services(&self) -> Result<Vec<ServiceInfo>> {
        Ok(self.client.services()?)
    }

    fn search(&self, req: &SearchRequest) -> Result<SearchResponse> {
        Ok(self.client.search(req)?)
    }

    fn summaries(&self, ids: &[u32]) -> Result<Vec<FileSummary>> {
        ids.iter()
            .map(|id| Ok(self.client.detail(*id)?.summary))
            .collect()
    }

    fn detail(&self, reference: &str) -> Result<FileDetail> {
        let id = self.client.resolve(reference)?;
        Ok(self.client.detail(id)?)
    }

    fn autocomplete(
        &self,
        prefix: &str,
        service: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AutocompleteHit>> {
        Ok(self.client.autocomplete(prefix, service, limit)?)
    }

    fn edit_tags(&self, reference: &str, body: &TagEditBody) -> Result<u64> {
        let id = self.client.resolve(reference)?;
        Ok(self.client.edit_tags(id, body)?.changes)
    }

    fn set_inbox(&self, refs: &[String], in_inbox: bool) -> Result<u64> {
        let ids = self.ids(refs)?;
        let r = if in_inbox {
            self.client.inbox(&ids)?
        } else {
            self.client.archive(&ids)?
        };
        Ok(r.affected)
    }

    fn trash(&self, refs: &[String], reason: Option<&str>) -> Result<u64> {
        Ok(self.client.trash(&self.ids(refs)?, reason)?.affected)
    }

    fn restore(&self, refs: &[String]) -> Result<u64> {
        Ok(self.client.restore(&self.ids(refs)?)?.affected)
    }

    fn purge(&self, refs: &[String]) -> Result<PurgeReport> {
        Ok(self.client.purge(&self.ids(refs)?)?)
    }

    fn discard(&self, refs: &[String]) -> Result<PurgeReport> {
        Ok(self.client.discard(&self.ids(refs)?)?)
    }

    fn similar(&self, reference: &str, distance: u32, limit: usize) -> Result<Vec<SimilarHit>> {
        let id = self.client.resolve(reference)?;
        Ok(self.client.similar(id, distance, limit)?)
    }

    fn duplicates(&self, distance: u32, limit: usize) -> Result<DuplicatesResponse> {
        Ok(self.client.duplicates(distance, limit)?)
    }

    fn import_files(
        &self,
        files: &[PathBuf],
        opts: &CliImportOptions,
        progress: ImportProgress<'_>,
    ) -> Result<ImportSummary> {
        let query = UploadQuery {
            tags: opts.tags.clone(),
            tag_service: opts.tag_service.clone(),
            archived: opts.archived,
            allow_deleted: opts.allow_deleted,
            url: None,
            page: None,
        };
        let mut summary = ImportSummary::default();
        for path in files {
            let outcome = std::fs::read(path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| self.client.upload(bytes, &query).map_err(|e| e.to_string()));
            match outcome {
                Ok(res) => {
                    summary.count(res.result.status);
                    progress(path, None);
                }
                Err(e) => {
                    summary.failed += 1;
                    progress(path, Some(&e));
                }
            }
        }
        Ok(summary)
    }

    fn import_server_paths(
        &self,
        paths: &[PathBuf],
        opts: &CliImportOptions,
    ) -> Result<ImportSummary> {
        let body = ImportBody {
            paths: paths.to_vec(),
            tags: opts.tags.clone(),
            tag_service: opts.tag_service.clone(),
            archived: opts.archived,
            allow_deleted: opts.allow_deleted,
        };
        let res = self.client.import_paths(&body)?;
        for r in &res.results {
            if let Some(e) = &r.error {
                eprintln!("failed {}: {e}", r.path.display());
            }
        }
        Ok(res.summary)
    }

    fn access_keys(&self) -> Result<Vec<AccessKeyInfo>> {
        Ok(self.client.access_keys()?)
    }

    fn create_key(
        &self,
        name: &str,
        permissions: &[String],
        role: hyrust_core::Role,
    ) -> Result<String> {
        let body = CreateKeyBody {
            name: name.to_string(),
            permissions: permissions.to_vec(),
            role: Some(role),
            sees: None,
        };
        Ok(self.client.create_key(&body)?.access_key)
    }

    fn revoke_key(&self, key: &str) -> Result<bool> {
        Ok(self.client.revoke_key(key)?.revoked)
    }

    fn rebuild_index(&self) -> Result<RebuildResponse> {
        Ok(self.client.rebuild_index()?)
    }

    fn jobs(&self) -> Result<Vec<JobInfo>> {
        Ok(self.client.jobs()?)
    }

    fn job(&self, id: u64) -> Result<JobInfo> {
        Ok(self.client.job(id)?)
    }

    fn job_items(
        &self,
        id: u64,
        offset: u32,
        limit: usize,
        status: Option<&str>,
    ) -> Result<JobItemsResponse> {
        Ok(self.client.job_items(id, offset, limit, status)?)
    }

    fn job_action(&self, id: u64, action: &str) -> Result<JobInfo> {
        Ok(self.client.job_action(id, action)?)
    }

    fn delete_job(&self, id: u64) -> Result<bool> {
        Ok(self.client.delete_job(id)?.deleted)
    }

    fn create_job(
        &self,
        body: &CreateJobBody,
        progress: &mut dyn FnMut(&JobInfo),
    ) -> Result<JobInfo> {
        let job = self.client.create_job(body)?;
        progress(&job);
        Ok(job)
    }

    fn downloaders(&self) -> Result<DownloadersInfo> {
        Ok(self.client.downloaders()?)
    }

    fn import_downloaders(&self, json: &str) -> Result<ImportDownloadersResponse> {
        Ok(self.client.import_downloaders(json)?)
    }

    fn subscriptions(&self) -> Result<Vec<SubscriptionInfo>> {
        Ok(self.client.subscriptions()?)
    }

    fn create_subscription(&self, body: &SubscriptionBody) -> Result<SubscriptionInfo> {
        Ok(self.client.create_subscription(body)?)
    }

    fn delete_subscription(&self, id: u64) -> Result<bool> {
        Ok(self.client.delete_subscription(id)?.deleted)
    }

    fn subscription_action(&self, id: u64, action: &str) -> Result<SubscriptionInfo> {
        Ok(self.client.subscription_action(id, action)?)
    }
}
