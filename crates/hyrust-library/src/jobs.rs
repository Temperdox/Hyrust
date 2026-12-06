//! Background job records: queueing, progress and logs. The runner that
//! executes jobs lives in `hyrust-jobs`; this module is the storage side so
//! the CLI and API see the same state.

use hyrust_api_types::{Change, ChangedField};
use hyrust_core::{FileId, JobItemRecord, JobKind, JobLogLine, JobRecord, LogLevel, Tag, now_ms};

use crate::{ImportOptions, Library, LibraryError, Result};

impl Library {
    /// Queue a job. `params` is the kind-specific JSON blob; `sources` become
    /// the pending items.
    pub fn create_job(
        &self,
        kind: JobKind,
        name: &str,
        params: &str,
        sources: &[String],
    ) -> Result<JobRecord> {
        let mut w = self.store.write()?;
        let id = w.create_job(kind, name, params, sources, now_ms())?;
        let rec = w.job(id)?.expect("job just written");
        w.commit()?;
        self.emit(Change::JobChanged { id });
        Ok(rec)
    }

    /// Queue a job whose items carry payloads (JSON the runner reads back),
    /// written together so the runner never sees the job without them.
    pub fn create_job_with_payloads(
        &self,
        kind: JobKind,
        name: &str,
        params: &str,
        items: &[(String, Option<String>)],
    ) -> Result<JobRecord> {
        let mut w = self.store.write()?;
        let now = now_ms();
        let id = w.create_job(kind, name, params, &[], now)?;
        let rec = w.append_job_items(id, items, now)?.expect("job just written");
        w.commit()?;
        self.emit(Change::JobChanged { id });
        Ok(rec)
    }

    /// Every job, newest first.
    pub fn jobs(&self) -> Result<Vec<JobRecord>> {
        Ok(self.store.read()?.jobs()?)
    }

    pub fn job(&self, id: u64) -> Result<JobRecord> {
        self.store
            .read()?
            .job(id)?
            .ok_or(LibraryError::NoSuchJob(id))
    }

    pub fn job_items(
        &self,
        id: u64,
        offset: u32,
        limit: usize,
    ) -> Result<Vec<(u32, JobItemRecord)>> {
        Ok(self.store.read()?.job_items(id, offset, limit)?)
    }

    pub fn job_item(&self, id: u64, index: u32) -> Result<Option<JobItemRecord>> {
        Ok(self.store.read()?.job_item(id, index)?)
    }

    /// Add items to a running or queued job (gallery pages queue the posts
    /// they find). Payloads are JSON blobs the runner reads back.
    pub fn append_job_items(
        &self,
        id: u64,
        sources: &[(String, Option<String>)],
    ) -> Result<JobRecord> {
        let mut w = self.store.write()?;
        let rec = w
            .append_job_items(id, sources, now_ms())?
            .ok_or(LibraryError::NoSuchJob(id))?;
        w.commit()?;
        Ok(rec)
    }

    pub fn job_item_payload(&self, id: u64, index: u32) -> Result<Option<String>> {
        Ok(self.store.read()?.job_item_payload(id, index)?)
    }

    /// The file known under an MD5, if any.
    /// The file with this MD5 that the library holds or remembers
    /// deleting (see `files_with_url`).
    pub fn file_by_md5(&self, md5: &hyrust_core::Md5) -> Result<Option<FileId>> {
        let read = self.store.read()?;
        let Some(id) = read.file_id_by_md5(md5)? else { return Ok(None) };
        Ok(self.kept(&read, id)?.then_some(id))
    }

    /// Whether the library holds a file or remembers deleting it: it is in
    /// a file domain or the trash, or a deletion record names it. A file
    /// removed "as if never imported" (`discard`) is neither; its record
    /// stays only because file ids are never reused, and nothing that asks
    /// "do we have this already?" may count it.
    fn kept(&self, read: &hyrust_store::ReadTxn, file: FileId) -> Result<bool> {
        for s in read.services()? {
            if s.kind.is_file_domain() && (read.domain_membership(s.id, file)?.is_some() || read.deletion_record(s.id, file)?.is_some()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Replace a file's notes by name, keeping other notes.
    pub fn add_notes(&self, file: FileId, notes: &[(String, String)]) -> Result<()> {
        if notes.is_empty() {
            return Ok(());
        }
        let mut w = self.store.write()?;
        let mut current = self.store.read()?.notes(file)?;
        for (name, text) in notes {
            match current.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 = text.clone(),
                None => current.push((name.clone(), text.clone())),
            }
        }
        current.sort_by(|a, b| a.0.cmp(&b.0));
        w.set_notes(file, &current)?;
        w.commit()?;
        self.emit_files_changed(&[file], ChangedField::Notes);
        Ok(())
    }

    // Downloader definitions imported by the user (Hydrus JSON), replayed
    // over the built-ins at startup.

    pub fn add_downloader_import(&self, json: &str) -> Result<u64> {
        let mut w = self.store.write()?;
        let id = w.add_downloader_import(json)?;
        w.commit()?;
        Ok(id)
    }

    pub fn downloader_imports(&self) -> Result<Vec<(u64, String)>> {
        Ok(self.store.read()?.downloader_imports()?)
    }

    pub fn delete_downloader_import(&self, id: u64) -> Result<bool> {
        let mut w = self.store.write()?;
        let r = w.delete_downloader_import(id)?;
        w.commit()?;
        Ok(r)
    }

    pub fn job_log(&self, id: u64, after: u32, limit: usize) -> Result<Vec<(u32, JobLogLine)>> {
        Ok(self.store.read()?.job_log(id, after, limit)?)
    }

    /// Read-modify-write a job record in one transaction.
    pub fn update_job(&self, id: u64, f: impl FnOnce(&mut JobRecord)) -> Result<JobRecord> {
        let mut w = self.store.write()?;
        let mut rec = w.job(id)?.ok_or(LibraryError::NoSuchJob(id))?;
        f(&mut rec);
        rec.updated_ms = now_ms();
        w.put_job(&rec)?;
        w.commit()?;
        self.emit(Change::JobChanged { id });
        Ok(rec)
    }

    /// Store an item's new state and adjust the job's counters in the same
    /// transaction, so a crash never leaves them disagreeing.
    pub fn put_job_item(&self, id: u64, index: u32, item: &JobItemRecord) -> Result<JobRecord> {
        use hyrust_core::JobItemStatus as S;
        let mut w = self.store.write()?;
        let mut rec = w.job(id)?.ok_or(LibraryError::NoSuchJob(id))?;
        let before_item = w.job_item(id, index)?;
        let before = before_item.as_ref().map(|i| i.status);
        // Files added: done items that carry a file. Counted apart from
        // items, since a gallery page is an item too.
        let adds = |i: &JobItemRecord| (i.status == S::Done && i.file_id.is_some()) as i64;
        let files_delta = adds(item) - before_item.as_ref().map(adds).unwrap_or(0);
        let bump = |rec: &mut JobRecord, status: S, delta: i64| {
            let slot = match status {
                S::Done => Some(&mut rec.done),
                S::Skipped => Some(&mut rec.skipped),
                S::Failed => Some(&mut rec.failed),
                S::Pending | S::Working => None,
            };
            if let Some(n) = slot {
                *n = (*n as i64 + delta).max(0) as u32;
            }
        };
        if let Some(b) = before {
            bump(&mut rec, b, -1);
        }
        bump(&mut rec, item.status, 1);
        rec.files = (rec.files as i64 + files_delta).max(0) as u32;
        rec.updated_ms = now_ms();
        w.put_job_item(id, index, item)?;
        w.put_job(&rec)?;
        w.commit()?;
        self.emit(Change::JobChanged { id });
        Ok(rec)
    }

    pub fn log_job(&self, id: u64, level: LogLevel, text: impl Into<String>) -> Result<()> {
        let mut w = self.store.write()?;
        w.append_job_log(
            id,
            &JobLogLine {
                time_ms: now_ms(),
                level,
                text: text.into(),
            },
        )?;
        w.commit()?;
        self.emit(Change::JobChanged { id });
        Ok(())
    }

    pub fn delete_job(&self, id: u64) -> Result<bool> {
        let mut w = self.store.write()?;
        let existed = w.delete_job(id)?;
        w.commit()?;
        if existed {
            self.emit(Change::JobChanged { id });
        }
        Ok(existed)
    }

    /// Build import options from wire-level inputs (tag strings, service name).
    pub fn import_options_from(
        &self,
        tags: &[String],
        tag_service: Option<&str>,
        archived: bool,
        allow_deleted: bool,
    ) -> Result<ImportOptions> {
        let mut opts = ImportOptions {
            archived,
            allow_deleted,
            ..Default::default()
        };
        opts.tags = tags
            .iter()
            .map(|t| Tag::parse(t))
            .collect::<std::result::Result<_, _>>()?;
        if let Some(s) = tag_service {
            opts.tag_service = Some(self.resolve_service(s)?.id);
        }
        Ok(opts)
    }

    /// Associate URLs with a file (the source post and the direct file URL).
    pub fn add_file_urls(&self, file: FileId, urls: &[String]) -> Result<()> {
        if urls.is_empty() {
            return Ok(());
        }
        let mut w = self.store.write()?;
        let mut ids = Vec::with_capacity(urls.len());
        for u in urls {
            ids.push(w.intern_url(u)?);
        }
        ids.sort_unstable();
        ids.dedup();
        w.add_file_urls(file, &ids)?;
        w.commit()?;
        self.emit_files_changed(&[file], ChangedField::Urls);
        Ok(())
    }

    /// Files already known under a URL, for "already in db" checks.
    /// The files known under a url that the library holds or remembers
    /// deleting: what a download checks before fetching it again.
    pub fn files_with_url(&self, url: &str) -> Result<Vec<FileId>> {
        let read = self.store.read()?;
        let mut out = Vec::new();
        for id in read.files_with_url(url)? {
            if self.kept(&read, id)? {
                out.push(id);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_core::{JobItemStatus, JobState};

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    #[test]
    fn job_lifecycle_and_counters() {
        let (_d, lib) = lib();
        let job = lib
            .create_job(
                JobKind::ImportUrls,
                "test",
                "{}",
                &["http://a/1".into(), "http://a/2".into()],
            )
            .unwrap();
        assert_eq!(job.state, JobState::Queued);
        assert_eq!(job.total, 2);
        let items = lib.job_items(job.id, 0, 10).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].1.source, "http://a/2");

        let mut it = items[0].1.clone();
        it.status = JobItemStatus::Done;
        it.file_id = Some(7);
        let rec = lib.put_job_item(job.id, 0, &it).unwrap();
        assert_eq!((rec.done, rec.files), (1, 1));
        it.status = JobItemStatus::Failed;
        let rec = lib.put_job_item(job.id, 0, &it).unwrap();
        assert_eq!((rec.done, rec.failed, rec.files), (0, 1, 0));
        // A done item without a file (a gallery page) is not a file.
        it.status = JobItemStatus::Done;
        it.file_id = None;
        let rec = lib.put_job_item(job.id, 0, &it).unwrap();
        assert_eq!((rec.done, rec.files), (1, 0));

        lib.log_job(job.id, LogLevel::Info, "hello").unwrap();
        lib.log_job(job.id, LogLevel::Warn, "again").unwrap();
        let log = lib.job_log(job.id, 0, 10).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[1].0, 1);
        assert_eq!(lib.job_log(job.id, 1, 10).unwrap().len(), 1);

        let rec = lib
            .update_job(job.id, |r| r.state = JobState::Done)
            .unwrap();
        assert_eq!(rec.state, JobState::Done);
        assert_eq!(lib.jobs().unwrap().len(), 1);
        assert!(lib.delete_job(job.id).unwrap());
        assert!(lib.job_items(job.id, 0, 10).unwrap().is_empty());
        assert!(lib.job_log(job.id, 0, 10).unwrap().is_empty());
        assert!(matches!(lib.job(job.id), Err(LibraryError::NoSuchJob(_))));
    }

    #[test]
    fn urls_attach_to_files() {
        let (_d, lib) = lib();
        let png = {
            let mut img = image::RgbImage::new(4, 4);
            img.put_pixel(0, 0, image::Rgb([255, 0, 0]));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let res = lib
            .import_bytes(png, None, &ImportOptions::default())
            .unwrap();
        let id = FileId::new(res.id);
        lib.add_file_urls(id, &["https://x/post/1".into(), "https://x/f.png".into()])
            .unwrap();
        assert_eq!(lib.files_with_url("https://x/post/1").unwrap(), vec![id]);
        assert!(lib.files_with_url("https://x/other").unwrap().is_empty());
        assert_eq!(lib.detail(id).unwrap().unwrap().urls.len(), 2);
    }

    #[test]
    fn a_file_removed_as_if_never_imported_is_not_known_by_its_url_or_hash() {
        let (_dir, lib) = lib();
        let add = |bytes: &[u8], url: &str| {
            let id = FileId::new(lib.import_bytes(bytes.to_vec(), None, &ImportOptions::default()).unwrap().id);
            lib.add_file_urls(id, &[url.to_string()]).unwrap();
            id
        };
        let md5 = |bytes: &[u8]| hyrust_media::hash_bytes(bytes).md5;
        let (gone, deleted) = (add(b"gone", "https://x/gone"), add(b"deleted", "https://x/deleted"));
        assert_eq!(lib.file_by_md5(&md5(b"gone")).unwrap(), Some(gone));

        // Deleted the usual way: the library remembers, and a download of
        // the url is still skipped.
        lib.trash(&[deleted], None).unwrap();
        assert_eq!(lib.files_with_url("https://x/deleted").unwrap(), vec![deleted]);
        lib.purge(&[deleted]).unwrap();
        assert_eq!(lib.files_with_url("https://x/deleted").unwrap(), vec![deleted]);
        assert_eq!(lib.file_by_md5(&md5(b"deleted")).unwrap(), Some(deleted));

        // Removed as if never imported: nothing knows it any more.
        lib.discard(&[gone]).unwrap();
        assert!(lib.files_with_url("https://x/gone").unwrap().is_empty());
        assert_eq!(lib.file_by_md5(&md5(b"gone")).unwrap(), None);
        assert!(lib.store.read().unwrap().file_urls(gone).unwrap().is_empty());
        // One discarded before its urls were forgotten on the way out (an
        // older build's): still not known.
        let old = add(b"old", "https://x/old");
        lib.discard(&[old]).unwrap();
        lib.add_file_urls(old, &["https://x/old".to_string()]).unwrap();
        assert!(lib.files_with_url("https://x/old").unwrap().is_empty());

        // The same bytes come in again as a new import, and are known again.
        let again = lib.import_bytes(b"gone".to_vec(), None, &ImportOptions::default()).unwrap();
        lib.add_file_urls(FileId::new(again.id), &["https://x/gone".to_string()]).unwrap();
        assert_eq!(lib.files_with_url("https://x/gone").unwrap().len(), 1);
    }
}
