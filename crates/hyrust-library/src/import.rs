//! The import pipeline: hash, sniff, probe, thumbnail, perceptual hash, store.

use std::path::{Path, PathBuf};

use hyrust_api_types::{Change, ChangedField, ImportResult, ImportStatus, ImportSummary};
use hyrust_core::{
    FileId, FileMeta, MappingChange, MappingOp, Phash, ServiceId, Tag, TagId, now_ms,
};
use hyrust_media::{
    Thumbnail, ThumbnailOptions, detect_mime, hash_bytes, make_thumbnail, phash_from_bytes, probe,
};
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::{Library, LibraryError, Result};

#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// Tag service for `tags`. Defaults to the library's default tag service.
    pub tag_service: Option<ServiceId>,
    pub tags: Vec<Tag>,
    /// `None` skips thumbnails.
    pub thumbnails: Option<ThumbnailOptions>,
    pub phash: bool,
    /// Skip the inbox.
    pub archived: bool,
    /// Re-admit files that were deleted from this library before.
    pub allow_deleted: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            tag_service: None,
            tags: Vec::new(),
            thumbnails: Some(ThumbnailOptions::default()),
            phash: true,
            archived: false,
            allow_deleted: false,
        }
    }
}

enum Source {
    Bytes(Vec<u8>),
    Path(PathBuf),
}

struct Prepared {
    source: Source,
    meta: FileMeta,
    thumbnail: Option<Thumbnail>,
    phash: Option<Phash>,
}

fn prepare(bytes: &[u8], modified_time_ms: Option<u64>, opts: &ImportOptions) -> Prepared {
    let hashes = hash_bytes(bytes);
    let mime = detect_mime(bytes);
    let probed = probe(bytes, mime).unwrap_or_default();
    let thumbnail = match &opts.thumbnails {
        Some(t) if mime.is_image_like() => make_thumbnail(bytes, mime, t).ok(),
        _ => None,
    };
    let phash = if opts.phash && mime.is_image_like() {
        phash_from_bytes(bytes).ok().filter(|p| !p.is_blank())
    } else {
        None
    };
    Prepared {
        source: Source::Bytes(Vec::new()),
        meta: FileMeta {
            sha256: hashes.sha256,
            md5: Some(hashes.md5),
            sha1: Some(hashes.sha1),
            blake3: Some(hashes.blake3),
            size: hashes.size,
            mime,
            width: probed.width,
            height: probed.height,
            duration_ms: probed.duration_ms,
            num_frames: probed.num_frames,
            has_audio: probed.has_audio,
            import_time_ms: now_ms(),
            modified_time_ms,
        },
        thumbnail,
        phash,
    }
}

fn modified_of(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
}

impl Library {
    /// Import one file from memory.
    pub fn import_bytes(
        &self,
        bytes: Vec<u8>,
        modified_time_ms: Option<u64>,
        opts: &ImportOptions,
    ) -> Result<ImportResult> {
        let mut p = prepare(&bytes, modified_time_ms, opts);
        p.source = Source::Bytes(bytes);
        let mut results = self.commit_batch(vec![p], opts)?;
        Ok(results.remove(0))
    }

    /// Import one file from disk. The file is copied into the store.
    pub fn import_path(&self, path: &Path, opts: &ImportOptions) -> Result<ImportResult> {
        let bytes = self.read_import(path)?;
        let mut p = prepare(&bytes, modified_of(path), opts);
        drop(bytes);
        p.source = Source::Path(path.to_path_buf());
        let mut results = self.commit_batch(vec![p], opts)?;
        Ok(results.remove(0))
    }

    /// Expand directories recursively into a sorted list of files. The
    /// whole computer, and the system's own folders, are refused.
    pub fn collect_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
        let mut files: Vec<PathBuf> = Vec::new();
        for p in paths {
            crate::import_guard::check_start(p)?;
            if p.is_dir() {
                files.extend(
                    WalkDir::new(p)
                        .into_iter()
                        .filter_entry(|e| crate::import_guard::may_enter(e.path()))
                        .filter_map(|e| e.ok())
                        .filter(|e| e.file_type().is_file())
                        .map(|e| e.into_path()),
                );
            } else if p.is_file() {
                files.push(p.clone());
            }
        }
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// Import many files: prepared in parallel, written in batches.
    /// `on_each` is called per file with the outcome.
    pub fn import_paths(
        &self,
        files: &[PathBuf],
        opts: &ImportOptions,
        batch: usize,
        on_each: &mut dyn FnMut(&Path, std::result::Result<&ImportResult, &LibraryError>),
    ) -> Result<ImportSummary> {
        let batch = batch.max(1);
        let mut summary = ImportSummary::default();
        for chunk in files.chunks(batch) {
            let one = |path: &PathBuf| {
                let r = self.read_import(path).map(|bytes| {
                    let mut p = prepare(&bytes, modified_of(path), opts);
                    p.source = Source::Path(path.clone());
                    p
                });
                (path.clone(), r)
            };
            let (large, rest): (Vec<&PathBuf>, Vec<&PathBuf>) = chunk.iter().partition(|p| crate::import_guard::is_large(p));
            let mut prepared: Vec<(PathBuf, std::result::Result<Prepared, LibraryError>)> = rest.into_par_iter().map(one).collect();
            prepared.extend(large.into_iter().map(one));
            let mut ok_paths = Vec::new();
            let mut ok_prepared = Vec::new();
            for (path, r) in prepared {
                match r {
                    Ok(p) => {
                        ok_paths.push(path);
                        ok_prepared.push(p);
                    }
                    Err(e) => {
                        summary.failed += 1;
                        on_each(&path, Err(&e));
                    }
                }
            }
            let results = self.commit_batch(ok_prepared, opts)?;
            for (path, r) in ok_paths.iter().zip(&results) {
                summary.count(r.status);
                on_each(path, Ok(r));
            }
        }
        Ok(summary)
    }

    fn commit_batch(
        &self,
        prepared: Vec<Prepared>,
        opts: &ImportOptions,
    ) -> Result<Vec<ImportResult>> {
        if prepared.is_empty() {
            return Ok(Vec::new());
        }
        let my_files = self.my_files()?.id;
        let trash = self.trash_service()?.id;
        let tag_service = match opts.tag_service {
            Some(s) => s,
            None if !opts.tags.is_empty() => self.default_tag_service()?.id,
            None => ServiceId::new(0),
        };
        let _disk = self.disk_lock.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        let mut w = self.store.write()?;
        let tag_ids: Vec<TagId> = opts
            .tags
            .iter()
            .map(|t| w.intern_tag(t))
            .collect::<std::result::Result<_, _>>()?;
        let mut members: Vec<(FileId, u64)> = Vec::new();
        let mut changes: Vec<MappingChange> = Vec::new();
        let mut results = Vec::with_capacity(prepared.len());
        let mut created_paths: Vec<PathBuf> = Vec::new();

        let outcome: Result<()> = (|| {
            for p in prepared {
                let outcome = w.add_file(p.meta.clone())?;
                let id = outcome.id();
                let mut resurrected = false;
                let status = if outcome.is_new() {
                    ImportStatus::Added
                } else {
                    match w.deletion_record(my_files, id)? {
                        Some(_) if !opts.allow_deleted => ImportStatus::SkippedDeleted,
                        Some(_) => {
                            w.clear_deletion(my_files, id)?;
                            // out of the trash too: left in both, emptying
                            // the trash would take the file that is back
                            w.clear_deletion(trash, id)?;
                            w.set_domain_membership(trash, &[(id, now)], false)?;
                            ImportStatus::Restored
                        }
                        // Known but in no domain and never deleted: the file was
                        // discarded, so it comes back as a fresh import.
                        None if w.domain_membership(my_files, id)?.is_none() => {
                            resurrected = true;
                            ImportStatus::Added
                        }
                        None => ImportStatus::AlreadyPresent,
                    }
                };
                let result = ImportResult {
                    id: id.raw(),
                    sha256: p.meta.sha256.to_hex(),
                    mime: p.meta.mime.mime_type().to_string(),
                    status,
                };
                if status == ImportStatus::SkippedDeleted {
                    results.push(result);
                    continue;
                }
                let dest = self.layout.file_path(&p.meta.sha256, p.meta.mime);
                if !dest.exists() {
                    match &p.source {
                        Source::Bytes(b) => crate::write::write_atomic(&dest, b)?,
                        Source::Path(src) => crate::write::copy_atomic(src, &dest)?,
                    }
                    created_paths.push(dest);
                }
                if let Some(thumb) = &p.thumbnail {
                    let tp = self.layout.thumbnail_path(&p.meta.sha256);
                    if !tp.exists() {
                        crate::write::write_atomic(&tp, &thumb.bytes)?;
                        created_paths.push(tp);
                    }
                }
                if resurrected {
                    w.update_file_meta(id, &p.meta)?;
                }
                if (outcome.is_new() || resurrected)
                    && let Some(ph) = p.phash
                {
                    w.set_phashes(id, &[ph])?;
                }
                if matches!(status, ImportStatus::Added | ImportStatus::Restored) {
                    members.push((id, now));
                }
                for tag in &tag_ids {
                    changes.push(MappingChange {
                        service: tag_service,
                        tag: *tag,
                        file: id,
                        op: MappingOp::Add,
                    });
                }
                results.push(result);
            }
            w.set_domain_membership(my_files, &members, true)?;
            if !opts.archived {
                let fresh: Vec<FileId> = members.iter().map(|(id, _)| *id).collect();
                w.set_inbox(&fresh, true)?;
            }
            w.apply_mappings(&changes, now)?;
            w.commit()?;
            Ok(())
        })();
        if let Err(e) = outcome {
            for p in created_paths {
                let _ = std::fs::remove_file(p);
            }
            return Err(e);
        }
        if tag_ids.is_empty() {
            self.index.invalidate_bitmaps();
        } else {
            self.index.invalidate();
        }
        // Videos get their thumbnail (and the size and duration only
        // ffprobe can read) now, before anyone is told they arrived.
        if self.video.is_some() {
            for r in &results {
                if matches!(r.status, ImportStatus::Added | ImportStatus::Restored)
                    && hyrust_core::Mime::from_mime_type(&r.mime).is_some_and(|m| m.is_video())
                {
                    let _ = self.thumbnail(FileId::new(r.id));
                }
            }
        }
        if !members.is_empty() {
            self.emit(Change::FilesAdded {
                ids: members.iter().map(|(id, _)| id.raw()).collect(),
            });
        }
        if !tag_ids.is_empty() {
            let present: Vec<FileId> = results
                .iter()
                .filter(|r| r.status == ImportStatus::AlreadyPresent)
                .map(|r| FileId::new(r.id))
                .collect();
            self.emit_files_changed(&present, ChangedField::Tags);
        }
        Ok(results)
    }
}
