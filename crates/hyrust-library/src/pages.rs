//! Pages: the interface's tabs, each a named search.
//!
//! They live here rather than in a browser so the same tabs show on every
//! device and external viewers can list what the user is looking at. File
//! order is not a page concern: arranging edits the files' import times
//! (see `arrange.rs`), so a page's files are simply its query sorted.

use hyrust_api_types::{
    Change, FileSummary, PageBody, PageFilesResponse, PageInfo, PageQuery, SearchRequest, SortField,
};
use hyrust_core::{PageRecord, now_ms};

use crate::{Library, LibraryError, Result};

/// Most files one page request may cover.
const MAX_PAGE_FILES: usize = 10_000;

fn info(rec: PageRecord) -> PageInfo {
    let query: PageQuery = serde_json::from_str(&rec.query_json).unwrap_or_default();
    PageInfo {
        id: rec.id,
        position: rec.position,
        kind: rec.kind,
        name: rec.name,
        query,
        updated_ms: rec.updated_ms,
    }
}

fn valid_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(LibraryError::Invalid(
            "page id must be 1-64 characters of [A-Za-z0-9_-]".into(),
        ));
    }
    Ok(())
}

impl Library {
    /// Every page in tab order.
    pub fn pages(&self) -> Result<Vec<PageInfo>> {
        Ok(self.store.read()?.pages()?.into_iter().map(info).collect())
    }

    pub fn page(&self, id: &str) -> Result<PageInfo> {
        self.store
            .read()?
            .page(id)?
            .map(info)
            .ok_or_else(|| LibraryError::NoSuchPage(id.to_string()))
    }

    /// Create or replace a page.
    pub fn put_page(&self, id: &str, body: &PageBody, client: Option<&str>) -> Result<PageInfo> {
        valid_id(id)?;
        if body.kind.is_empty() || body.kind.len() > 32 {
            return Err(LibraryError::Invalid(
                "page kind must be 1-32 characters".into(),
            ));
        }
        let rec = PageRecord {
            id: id.to_string(),
            position: body.position,
            kind: body.kind.clone(),
            name: body.name.chars().take(200).collect(),
            query_json: serde_json::to_string(&body.query)
                .map_err(|e| LibraryError::Invalid(e.to_string()))?,
            updated_ms: now_ms(),
        };
        let mut w = self.store.write()?;
        w.put_page(&rec)?;
        w.commit()?;
        self.emit_by(Change::PageChanged { id: id.to_string() }, client);
        Ok(info(rec))
    }

    pub fn delete_page(&self, id: &str, client: Option<&str>) -> Result<bool> {
        let mut w = self.store.write()?;
        let existed = w.delete_page(id)?;
        w.commit()?;
        if existed {
            self.emit_by(Change::PageDeleted { id: id.to_string() }, client);
        }
        Ok(existed)
    }

    /// A slice of a page's files, summaries included, in the page's sort.
    pub fn page_files(
        &self,
        id: &str,
        offset: usize,
        limit: usize,
        hidden: Option<&roaring::RoaringBitmap>,
    ) -> Result<PageFilesResponse> {
        let page = self.page(id)?;
        let q = &page.query;
        let sort: SortField = serde_json::from_value(serde_json::Value::String(q.sort.clone()))
            .unwrap_or(SortField::ImportTime);
        let req = SearchRequest {
            scope: q.scope.unwrap_or_default(),
            terms: q.terms.clone(),
            file_domain: q.file_domain.clone(),
            tag_domain: q.tag_domain.clone(),
            sort,
            descending: q.descending,
            seed: q.seed,
            offset,
            limit: limit.clamp(1, MAX_PAGE_FILES),
            ids_only: true,
        };
        let result = self.search_filtered(&req, hidden)?;
        let files: Vec<FileSummary> = self.summaries(&result.ids)?;
        Ok(PageFilesResponse {
            total: result.total,
            offset,
            ids: result.ids,
            files,
        })
    }
}
