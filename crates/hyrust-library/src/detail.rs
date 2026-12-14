//! Building the wire-type views of files.

use std::collections::HashMap;

use hyrust_api_types::{
    DeletionInfo, DomainInfo, FileDetail, FileSummary, NoteInfo, RatingInfo, ServiceTags,
};
use hyrust_core::{FileId, FileRecord, ServiceId, TagId};
use hyrust_store::ReadTxn;
use roaring::RoaringBitmap;

use crate::{Library, Result};

/// The namespace whose tags appear on thumbnails, as in Hydrus.
const BANNER_NAMESPACE: &str = "creator";

/// Per-call helpers so building many summaries stays cheap: one list of tag
/// services and one tag-string cache.
struct SummaryContext {
    inbox: RoaringBitmap,
    tag_services: Vec<ServiceId>,
    names: HashMap<TagId, String>,
}

impl SummaryContext {
    fn new(read: &ReadTxn) -> Result<Self> {
        Ok(Self {
            inbox: read.inbox_bitmap()?,
            tag_services: read
                .services()?
                .into_iter()
                .filter(|s| s.kind.is_tag_domain())
                .map(|s| s.id)
                .collect(),
            names: HashMap::new(),
        })
    }

    fn name(&mut self, read: &ReadTxn, id: TagId) -> Result<Option<String>> {
        if let Some(n) = self.names.get(&id) {
            return Ok(Some(n.clone()));
        }
        let name = read.tag(id)?.map(|t| t.to_string());
        if let Some(n) = &name {
            self.names.insert(id, n.clone());
        }
        Ok(name)
    }

    fn creators(&mut self, read: &ReadTxn, file: FileId) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        let services = self.tag_services.clone();
        for s in services {
            for t in read.file_tags(s, file)? {
                if let Some(n) = self.name(read, t)?
                    && let Some(rest) = n.strip_prefix(BANNER_NAMESPACE)
                    && let Some(sub) = rest.strip_prefix(':')
                    && !out.iter().any(|x| x == sub)
                {
                    out.push(sub.to_string());
                }
            }
        }
        out.sort();
        Ok(out)
    }
}

impl Library {
    fn summary_of(
        &self,
        read: &ReadTxn,
        ctx: &mut SummaryContext,
        rec: &FileRecord,
    ) -> Result<FileSummary> {
        let m = &rec.meta;
        Ok(FileSummary {
            id: rec.id.raw(),
            sha256: m.sha256.to_hex(),
            mime: m.mime.mime_type().to_string(),
            mime_name: m.mime.display_name(),
            extension: m.mime.extension().to_string(),
            size: m.size,
            width: m.width,
            height: m.height,
            duration_ms: m.duration_ms,
            num_frames: m.num_frames,
            has_audio: m.has_audio,
            import_time_ms: m.import_time_ms,
            inbox: ctx.inbox.contains(rec.id.raw()),
            has_thumbnail: m.mime.has_thumbnail(),
            creators: ctx.creators(read, rec.id)?,
        })
    }

    pub fn summary(&self, id: FileId) -> Result<Option<FileSummary>> {
        let read = self.store.read()?;
        let Some(rec) = read.file(id)? else {
            return Ok(None);
        };
        let mut ctx = SummaryContext::new(&read)?;
        Ok(Some(self.summary_of(&read, &mut ctx, &rec)?))
    }

    /// Summaries in the given order; unknown ids are dropped.
    pub fn summaries(&self, ids: &[u32]) -> Result<Vec<FileSummary>> {
        let read = self.store.read()?;
        let mut ctx = SummaryContext::new(&read)?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(rec) = read.file(FileId::new(*id))? {
                out.push(self.summary_of(&read, &mut ctx, &rec)?);
            }
        }
        Ok(out)
    }

    fn tag_names(&self, read: &ReadTxn, service: ServiceId, file: FileId) -> Result<Vec<String>> {
        let mut names = Vec::new();
        for t in read.file_tags(service, file)? {
            if let Some(tag) = read.tag(t)? {
                names.push(tag.to_string());
            }
        }
        names.sort();
        Ok(names)
    }

    /// The file's tags in a service as displayed: siblings collapsed and
    /// parents added by the rules that apply to the service.
    pub(crate) fn display_names(
        &self,
        read: &ReadTxn,
        service: ServiceId,
        file: FileId,
    ) -> Result<Vec<String>> {
        let storage = read.file_tags(service, file)?;
        let rules = self.index.rules_for(read, &[service])?;
        let shown = if rules.is_empty() {
            storage
        } else {
            rules.display(&storage)
        };
        let mut names = Vec::new();
        for t in shown {
            if let Some(tag) = read.tag(t)? {
                names.push(tag.to_string());
            }
        }
        names.sort();
        Ok(names)
    }

    pub fn detail(&self, id: FileId) -> Result<Option<FileDetail>> {
        let read = self.store.read()?;
        let Some(rec) = read.file(id)? else {
            return Ok(None);
        };
        let mut ctx = SummaryContext::new(&read)?;
        let summary = self.summary_of(&read, &mut ctx, &rec)?;
        let services = read.services()?;
        let mut tags = Vec::new();
        let mut ratings = Vec::new();
        let mut domains = Vec::new();
        let mut deleted_from = Vec::new();
        for s in &services {
            if s.kind.is_tag_domain() {
                let names = self.tag_names(&read, s.id, id)?;
                if !names.is_empty() {
                    let display = self.display_names(&read, s.id, id)?;
                    let mut ai = Vec::new();
                    for (t, who) in read.mapping_actors(s.id, id)? {
                        if who.starts_with("ai")
                            && let Some(tag) = read.tag(t)?
                        {
                            ai.push(tag.to_string());
                        }
                    }
                    ai.sort();
                    tags.push(ServiceTags {
                        service_id: s.id.raw(),
                        service_name: s.name.clone(),
                        tags: names,
                        display,
                        ai,
                    });
                }
            }
            if s.kind.is_rating()
                && let Some(value) = read.rating(s.id, id)?
            {
                ratings.push(RatingInfo {
                    service_id: s.id.raw(),
                    service_name: s.name.clone(),
                    value,
                });
            }
            if s.kind.is_file_domain() {
                if let Some(since) = read.domain_membership(s.id, id)? {
                    domains.push(DomainInfo {
                        service_id: s.id.raw(),
                        service_name: s.name.clone(),
                        since_ms: since,
                    });
                }
                if let Some(d) = read.deletion_record(s.id, id)? {
                    deleted_from.push(DeletionInfo {
                        service_id: s.id.raw(),
                        service_name: s.name.clone(),
                        deleted_at_ms: d.deleted_at_ms,
                        reason: d.reason,
                    });
                }
            }
        }
        let m = &rec.meta;
        Ok(Some(FileDetail {
            summary,
            md5: m.md5.map(|h| h.to_hex()),
            sha1: m.sha1.map(|h| h.to_hex()),
            blake3: m.blake3.map(|h| h.to_hex()),
            modified_time_ms: m.modified_time_ms,
            tags,
            urls: read.file_urls(id)?,
            notes: read
                .notes(id)?
                .into_iter()
                .map(|(name, text)| NoteInfo { name, text })
                .collect(),
            ratings,
            domains,
            deleted_from,
            phashes: read.phashes(id)?.iter().map(|p| p.to_hex()).collect(),
            duplicate_group: read.duplicate_group_of(id)?,
        }))
    }
}
