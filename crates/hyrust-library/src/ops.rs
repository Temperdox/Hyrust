//! File operations: thumbnails, content, tags, inbox, trash, similarity.

use std::path::{Path, PathBuf};
use std::time::Instant;

use hyrust_api_types::{
    Change, ChangedField, DuplicatePair, DuplicatesResponse, PurgeReport, SimilarHit,
};
use hyrust_core::{
    DeletedFileRecord, FileId, FileMeta, MappingChange, MappingOp, Mime, ServiceId, Tag, now_ms,
};
use hyrust_index::AutocompleteEntry;
use hyrust_media::{ThumbnailOptions, detect_mime, make_thumbnail, thumbnail_from_image};

use crate::{Library, LibraryError, Result};

#[derive(Clone, Debug, Default)]
pub struct TagEdit {
    pub add: Vec<Tag>,
    pub remove: Vec<Tag>,
}

impl Library {
    /// Thumbnail bytes and their type, generating and caching one when the
    /// file has none yet.
    pub fn thumbnail(&self, id: FileId) -> Result<Option<(Vec<u8>, Mime)>> {
        let read = self.store.read()?;
        let Some(rec) = read.file(id)? else {
            return Ok(None);
        };
        drop(read);
        let path = self.layout.thumbnail_path(&rec.meta.sha256);
        if let Ok(bytes) = std::fs::read(&path) {
            let mime = detect_mime(&bytes);
            return Ok(Some((bytes, mime)));
        }
        if rec.meta.mime.is_video() {
            return self.video_thumbnail(id, &rec.meta, &path);
        }
        if !rec.meta.mime.is_image_like() {
            return Ok(None);
        }
        let source = self.layout.file_path(&rec.meta.sha256, rec.meta.mime);
        let bytes = std::fs::read(&source)?;
        let thumb = make_thumbnail(&bytes, rec.meta.mime, &ThumbnailOptions::default())?;
        let _ = crate::write::write_atomic(&path, &thumb.bytes);
        Ok(Some((thumb.bytes, thumb.mime)))
    }

    /// The smaller copy of a picture for a viewer to show first. Made the
    /// first time it is asked for and kept. `None` for what is not a picture.
    pub fn preview(&self, id: FileId) -> Result<Option<(Vec<u8>, Mime)>> {
        let read = self.store.read()?;
        let Some(rec) = read.file(id)? else {
            return Ok(None);
        };
        drop(read);
        if !rec.meta.mime.is_image_like() {
            return Ok(None);
        }
        let path = self.layout.preview_path(&rec.meta.sha256);
        if let Ok(bytes) = std::fs::read(&path) {
            let mime = detect_mime(&bytes);
            return Ok(Some((bytes, mime)));
        }
        let source = self.layout.file_path(&rec.meta.sha256, rec.meta.mime);
        let bytes = std::fs::read(&source)?;
        let made = hyrust_media::thumb::make_preview(&bytes, rec.meta.mime)?;
        let _ = crate::write::write_atomic(&path, &made.bytes);
        Ok(Some((made.bytes, made.mime)))
    }

    /// A video's thumbnail through ffmpeg, cached at `thumb_path`; the
    /// probe it takes fills in the size, duration and audio the import could
    /// not read. `None` without ffmpeg or when the video will not decode.
    fn video_thumbnail(
        &self,
        id: FileId,
        meta: &FileMeta,
        thumb_path: &Path,
    ) -> Result<Option<(Vec<u8>, Mime)>> {
        let Some(tools) = self.video.as_deref() else {
            return Ok(None);
        };
        let key = meta.sha256.to_hex();
        if self
            .video_failed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
        {
            return Ok(None);
        }
        let source = self.layout.file_path(&meta.sha256, meta.mime);
        let made = tools.thumbnail_frame(&source).and_then(|(img, info)| {
            Ok((
                thumbnail_from_image(img, &ThumbnailOptions::default())?,
                info,
            ))
        });
        match made {
            Ok((thumb, info)) => {
                if let Some(dir) = thumb_path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = crate::write::write_atomic(thumb_path, &thumb.bytes);
                self.fill_video_meta(id, &info)?;
                Ok(Some((thumb.bytes, thumb.mime)))
            }
            Err(_) => {
                self.video_failed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key);
                Ok(None)
            }
        }
    }

    /// Fills in what a video's record lacks from an ffprobe reading,
    /// leaving anything already known alone.
    fn fill_video_meta(&self, id: FileId, info: &hyrust_media::ProbeInfo) -> Result<()> {
        let mut w = self.store.write()?;
        let Some(mut meta) = w.file_meta(id)? else {
            return Ok(());
        };
        let before = (
            meta.width,
            meta.height,
            meta.duration_ms,
            meta.num_frames,
            meta.has_audio,
        );
        meta.width = meta.width.or(info.width);
        meta.height = meta.height.or(info.height);
        meta.duration_ms = meta.duration_ms.or(info.duration_ms);
        meta.num_frames = meta.num_frames.or(info.num_frames);
        meta.has_audio = meta.has_audio.or(info.has_audio);
        if before
            == (
                meta.width,
                meta.height,
                meta.duration_ms,
                meta.num_frames,
                meta.has_audio,
            )
        {
            return w.abort().map_err(Into::into);
        }
        w.update_file_meta(id, &meta)?;
        w.commit()?;
        self.index.invalidate_bitmaps();
        Ok(())
    }

    pub fn content_path(&self, id: FileId) -> Result<Option<(PathBuf, Mime)>> {
        let read = self.store.read()?;
        Ok(read.file(id)?.map(|rec| {
            (
                self.layout.file_path(&rec.meta.sha256, rec.meta.mime),
                rec.meta.mime,
            )
        }))
    }

    /// Resolve an optional tag service spec for writes. Writes need a concrete
    /// service; the default is the library's "my tags".
    pub fn tag_service_for_write(&self, spec: Option<&str>) -> Result<ServiceId> {
        match spec.map(str::trim) {
            None | Some("") | Some("all") | Some("all known tags") => {
                Ok(self.default_tag_service()?.id)
            }
            Some(s) => Ok(self.resolve_service(s)?.id),
        }
    }

    /// Resolve an optional tag service spec for reads: `None` means all.
    pub fn tag_service_for_read(&self, spec: Option<&str>) -> Result<Option<ServiceId>> {
        match spec.map(str::trim) {
            None | Some("") | Some("all") | Some("all known tags") => Ok(None),
            Some(s) => Ok(Some(self.resolve_service(s)?.id)),
        }
    }

    /// Add and remove tags on one file in one tag service. Returns the number
    /// of changes that took effect.
    pub fn edit_tags(&self, id: FileId, service: ServiceId, edit: &TagEdit) -> Result<u64> {
        self.edit_tags_many(&[id], service, edit)
    }

    /// The same edit applied to every file in `ids`, in one transaction.
    pub fn edit_tags_many(
        &self,
        ids: &[FileId],
        service: ServiceId,
        edit: &TagEdit,
    ) -> Result<u64> {
        self.edit_tags_many_as(ids, service, edit, None)
    }

    /// An edit with a named non-human origin (`"ai:<key name>"`): the
    /// added tags are remembered as applied by it and shown as such.
    pub fn edit_tags_many_as(
        &self,
        ids: &[FileId],
        service: ServiceId,
        edit: &TagEdit,
        actor: Option<&str>,
    ) -> Result<u64> {
        let svc = self.service(service)?;
        if !svc.kind.is_tag_domain() {
            return Err(LibraryError::Invalid(format!(
                "service {} is not a tag service",
                svc.id
            )));
        }
        if ids.is_empty() || (edit.add.is_empty() && edit.remove.is_empty()) {
            return Ok(0);
        }
        let mut w = self.store.write()?;
        let mut changes = Vec::with_capacity(ids.len() * (edit.add.len() + edit.remove.len()));
        let add_ids: Vec<_> = edit
            .add
            .iter()
            .map(|t| w.intern_tag(t))
            .collect::<std::result::Result<_, _>>()?;
        let mut remove_ids = Vec::new();
        for tag in &edit.remove {
            if let Some(t) = w.tag_id(tag)? {
                remove_ids.push(t);
            }
        }
        for id in ids {
            for t in &add_ids {
                changes.push(MappingChange {
                    service,
                    tag: *t,
                    file: *id,
                    op: MappingOp::Add,
                });
            }
            for t in &remove_ids {
                changes.push(MappingChange {
                    service,
                    tag: *t,
                    file: *id,
                    op: MappingOp::Remove,
                });
            }
        }
        let n = w.apply_mappings(&changes, now_ms())?;
        w.set_mapping_actors(&changes, actor)?;
        w.commit()?;
        if edit.add.is_empty() {
            self.index.invalidate_bitmaps();
        } else {
            self.index.invalidate();
        }
        if n > 0 {
            self.emit_files_changed(ids, ChangedField::Tags);
        }
        Ok(n)
    }

    pub fn set_inbox(&self, ids: &[FileId], in_inbox: bool) -> Result<()> {
        let mut w = self.store.write()?;
        w.set_inbox(ids, in_inbox)?;
        w.commit()?;
        self.emit_files_changed(ids, ChangedField::Inbox);
        Ok(())
    }

    /// Move files from "my files" to the trash. Returns how many moved.
    pub fn trash(&self, ids: &[FileId], reason: Option<&str>) -> Result<u64> {
        let from = self.my_files()?.id;
        let to = self.trash_service()?.id;
        self.move_files(ids, from, to, reason)
    }

    pub fn restore(&self, ids: &[FileId]) -> Result<u64> {
        let from = self.trash_service()?.id;
        let to = self.my_files()?.id;
        self.move_files(ids, from, to, None)
    }

    fn move_files(
        &self,
        ids: &[FileId],
        from: ServiceId,
        to: ServiceId,
        reason: Option<&str>,
    ) -> Result<u64> {
        let movable: Vec<FileId> = {
            let read = self.store.read()?;
            let mut v = Vec::new();
            for id in ids {
                if read.domain_membership(from, *id)?.is_some() {
                    v.push(*id);
                }
            }
            v
        };
        let mut w = self.store.write()?;
        w.move_files(from, to, &movable, now_ms(), reason)?;
        w.commit()?;
        self.index.invalidate_bitmaps();
        self.emit_files_changed(&movable, ChangedField::Domain);
        Ok(movable.len() as u64)
    }

    /// Permanently delete trashed files from disk.
    pub fn purge(&self, ids: &[FileId]) -> Result<PurgeReport> {
        let trash = self.trash_service()?.id;
        let mut report = PurgeReport::default();
        let victims = {
            let read = self.store.read()?;
            let mut v = Vec::new();
            for id in ids {
                if read.domain_membership(trash, *id)?.is_none() {
                    report.not_in_trash.push(id.raw());
                } else if let Some(rec) = read.file(*id)? {
                    v.push(rec);
                }
            }
            v
        };
        if victims.is_empty() {
            return Ok(report);
        }
        let now = now_ms();
        let mut w = self.store.write()?;
        let stamped: Vec<(FileId, u64)> = victims.iter().map(|v| (v.id, now)).collect();
        w.set_domain_membership(trash, &stamped, false)?;
        for v in &victims {
            w.record_deletion(
                trash,
                v.id,
                &DeletedFileRecord {
                    deleted_at_ms: now,
                    original_import_ms: Some(v.meta.import_time_ms),
                    reason: Some("purged".into()),
                },
            )?;
            w.set_inbox(&[v.id], false)?;
        }
        w.commit()?;
        self.index.invalidate_bitmaps();
        for v in &victims {
            for p in [
                self.layout.file_path(&v.meta.sha256, v.meta.mime),
                self.layout.thumbnail_path(&v.meta.sha256),
                self.layout.preview_path(&v.meta.sha256),
            ] {
                if std::fs::remove_file(&p).is_ok() {
                    report.paths_removed += 1;
                }
            }
            report.purged.push(v.id.raw());
        }
        self.emit(Change::FilesPurged {
            ids: report.purged.clone(),
        });
        Ok(report)
    }

    /// Remove files as if they had never been imported: out of every local
    /// file domain, no deletion record left behind, the urls they were
    /// seen at forgotten, bytes and thumbnail gone. Unlike `purge` this
    /// works from any domain, and the same bytes or the same url import
    /// again later as a new file.
    pub fn discard(&self, ids: &[FileId]) -> Result<PurgeReport> {
        let my_files = self.my_files()?.id;
        let trash = self.trash_service()?.id;
        let mut report = PurgeReport::default();
        let (victims, urls) = {
            let read = self.store.read()?;
            let (mut v, mut urls) = (Vec::new(), Vec::new());
            for id in ids {
                if let Some(rec) = read.file(*id)? {
                    urls.push(read.file_urls(rec.id)?);
                    v.push(rec);
                }
            }
            (v, urls)
        };
        if victims.is_empty() {
            return Ok(report);
        }
        let now = now_ms();
        let mut w = self.store.write()?;
        let stamped: Vec<(FileId, u64)> = victims.iter().map(|v| (v.id, now)).collect();
        for domain in [my_files, trash] {
            w.set_domain_membership(domain, &stamped, false)?;
            for v in &victims {
                w.clear_deletion(domain, v.id)?;
            }
        }
        // A url still tied to the file would have a later download of it
        // skipped as "already in db".
        for (v, urls) in victims.iter().zip(&urls) {
            let mut known = Vec::new();
            for u in urls {
                if let Some(id) = w.url_id(u)? {
                    known.push(id);
                }
            }
            w.remove_file_urls(v.id, &known)?;
        }
        let ids: Vec<FileId> = victims.iter().map(|v| v.id).collect();
        w.set_inbox(&ids, false)?;
        w.commit()?;
        self.index.invalidate_bitmaps();
        for v in &victims {
            for p in [
                self.layout.file_path(&v.meta.sha256, v.meta.mime),
                self.layout.thumbnail_path(&v.meta.sha256),
                self.layout.preview_path(&v.meta.sha256),
            ] {
                if std::fs::remove_file(&p).is_ok() {
                    report.paths_removed += 1;
                }
            }
            report.purged.push(v.id.raw());
        }
        self.emit(Change::FilesPurged {
            ids: report.purged.clone(),
        });
        Ok(report)
    }

    /// Autocomplete in one tag service, or all with `None`.
    pub fn autocomplete(
        &self,
        service: Option<ServiceId>,
        prefix: &str,
        limit: usize,
        display: bool,
    ) -> Result<Vec<AutocompleteEntry>> {
        Ok(self.index.autocomplete(service, prefix, limit, display)?)
    }

    /// Autocomplete for a caller with hidden files: counts leave them out,
    /// and the hidden tags themselves are never offered.
    pub fn autocomplete_visible(
        &self,
        service: Option<ServiceId>,
        prefix: &str,
        limit: usize,
        display: bool,
        hidden_tags: &[String],
        hidden: Option<&roaring::RoaringBitmap>,
    ) -> Result<Vec<AutocompleteEntry>> {
        // Under a rule, only files that are somewhere count: the rule hides
        // every such file with its tags, so a hidden tag (or one only hidden
        // files carry) comes to nothing and is not offered. Counting tags
        // known for files that are in no file domain would bring it back.
        let within = match hidden {
            Some(_) => {
                let read = self.store.read()?;
                let mut all = roaring::RoaringBitmap::new();
                for s in self.services()? {
                    if matches!(s.kind, hyrust_core::ServiceKind::LocalFiles | hyrust_core::ServiceKind::Trash | hyrust_core::ServiceKind::FileRepository) {
                        all |= read.domain_bitmap(s.id)?;
                    }
                }
                Some(all)
            }
            None => None,
        };
        let mut hits = self.index.autocomplete_excluding(
            service,
            prefix,
            limit + hidden_tags.len(),
            display,
            hidden,
            within.as_ref(),
        )?;
        hits.retain(|h| !hidden_tags.iter().any(|t| *t == h.tag.to_string()));
        hits.truncate(limit);
        Ok(hits)
    }

    /// Tags carried by `ids` with per-file counts, most common first.
    pub fn tag_summary(
        &self,
        service: Option<ServiceId>,
        ids: &[FileId],
        limit: usize,
        display: bool,
    ) -> Result<Vec<AutocompleteEntry>> {
        Ok(self.index.tag_summary(service, ids, limit, display)?)
    }

    /// Files perceptually similar to `id`, nearest first.
    pub fn similar(&self, id: FileId, max_distance: u32, limit: usize) -> Result<Vec<SimilarHit>> {
        let read = self.store.read()?;
        let mine = read.phashes(id)?;
        if mine.is_empty() {
            return Ok(Vec::new());
        }
        let mut hits: Vec<(u32, u32)> = Vec::new();
        for (other, ph) in read.all_phashes()? {
            if other == id {
                continue;
            }
            let d = mine
                .iter()
                .map(|m| m.hamming(&ph))
                .min()
                .unwrap_or(u32::MAX);
            if d <= max_distance {
                hits.push((d, other.raw()));
            }
        }
        hits.sort();
        hits.dedup_by_key(|h| h.1);
        Ok(hits
            .into_iter()
            .take(limit)
            .map(|(distance, id)| SimilarHit { id, distance })
            .collect())
    }

    /// Every pair within `max_distance`, nearest first.
    pub fn duplicate_pairs(&self, max_distance: u32, limit: usize) -> Result<DuplicatesResponse> {
        let started = Instant::now();
        let all = self.store.read()?.all_phashes()?;
        let packed: Vec<(u64, u32)> = all.iter().map(|(id, p)| (p.as_u64(), id.raw())).collect();
        let mut pairs: Vec<(u32, u32, u32)> = Vec::new();
        for i in 0..packed.len() {
            let (a, ida) = packed[i];
            for &(b, idb) in &packed[i + 1..] {
                if ida == idb {
                    continue;
                }
                let d = (a ^ b).count_ones();
                if d <= max_distance {
                    pairs.push((d, ida.min(idb), ida.max(idb)));
                }
            }
        }
        pairs.sort();
        pairs.dedup();
        let total = pairs.len() as u64;
        Ok(DuplicatesResponse {
            pairs: pairs
                .into_iter()
                .take(limit)
                .map(|(distance, a, b)| DuplicatePair { a, b, distance })
                .collect(),
            total,
            elapsed_us: started.elapsed().as_micros() as u64,
        })
    }
}
