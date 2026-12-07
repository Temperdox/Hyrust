//! Search with sorting and paging on top of the bitmap index.

use std::time::Instant;

use hyrust_api_types::{InboxScope, SearchRequest, SearchResult, SortField};
use hyrust_core::{FileId, NumericField};
use hyrust_index::{Query, parse_terms};
use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};

fn numeric(sort: SortField) -> Option<NumericField> {
    Some(match sort {
        SortField::ImportTime => NumericField::ImportTime,
        SortField::Size => NumericField::Size,
        SortField::Width => NumericField::Width,
        SortField::Height => NumericField::Height,
        SortField::Duration => NumericField::Duration,
        SortField::NumFrames => NumericField::NumFrames,
        SortField::Id | SortField::Random => return None,
    })
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl Library {
    /// The matching set, unordered.
    pub fn search_bitmap(
        &self,
        terms: &[String],
        file_domain: Option<&str>,
        tag_domain: Option<&str>,
    ) -> Result<RoaringBitmap> {
        let fd = match file_domain {
            Some(s) => self.resolve_service(s)?,
            None => self.my_files()?,
        };
        let td = match tag_domain.map(str::trim) {
            None | Some("") | Some("all") | Some("all known tags") => None,
            Some(s) => Some(self.resolve_service(s)?.id),
        };
        // `system:job=N` (files a background job produced) is resolved here,
        // outside the index, which knows nothing about jobs.
        let mut job_filters: Vec<(bool, u64)> = Vec::new();
        // `system:detail<N` and `system:enlarged>=N` (what the quality scan
        // found) likewise.
        let mut quality_filters: Vec<(bool, RoaringBitmap)> = Vec::new();
        let mut plain: Vec<String> = Vec::new();
        for t in terms {
            let (negate, body) = match t.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, t.as_str()),
            };
            match body
                .trim()
                .strip_prefix("system:job=")
                .or_else(|| body.trim().strip_prefix("system:job:"))
            {
                Some(id) => {
                    let id: u64 = id.trim().parse().map_err(|_| {
                        LibraryError::Invalid(format!("{t:?}: job id must be a number"))
                    })?;
                    job_filters.push((negate, id));
                }
                None => match self.quality_term(body)? {
                    Some(files) => quality_filters.push((negate, files)),
                    None => plain.push(t.clone()),
                },
            }
        }
        let query = Query {
            file_domain: fd.id,
            tag_domain: td,
            predicates: parse_terms(&plain)?,
        };
        let mut result = self.index.search(&query)?;
        for (negate, files) in quality_filters {
            if negate {
                result -= files;
            } else {
                result &= files;
            }
        }
        for (negate, id) in job_filters {
            let bm = self.job_file_bitmap(id)?;
            if negate {
                result -= bm;
            } else {
                result &= bm;
            }
        }
        Ok(result)
    }

    /// A match set in a sort order: ids ascending or descending, a seeded
    /// shuffle, or one of the numeric fields.
    pub fn order(
        &self,
        matches: &RoaringBitmap,
        sort: SortField,
        descending: bool,
        seed: Option<u64>,
    ) -> Result<Vec<FileId>> {
        Ok(match sort {
            SortField::Id => {
                if descending {
                    matches.iter().rev().map(FileId::new).collect()
                } else {
                    matches.iter().map(FileId::new).collect()
                }
            }
            SortField::Random => {
                let seed = seed.unwrap_or_else(hyrust_core::now_ms);
                let mut v: Vec<(u64, u32)> = matches
                    .iter()
                    .map(|id| (splitmix(seed ^ id as u64), id))
                    .collect();
                v.sort_unstable();
                v.into_iter().map(|(_, id)| FileId::new(id)).collect()
            }
            other => {
                let field = numeric(other).expect("numeric sort");
                self.store.read()?.ordered_ids(field, descending, matches)?
            }
        })
    }

    pub fn search(&self, req: &SearchRequest) -> Result<SearchResult> {
        self.search_filtered(req, None)
    }

    /// A search that never returns files in `hidden` (a caller's content
    /// rules); the total excludes them too.
    pub fn search_filtered(
        &self,
        req: &SearchRequest,
        hidden: Option<&RoaringBitmap>,
    ) -> Result<SearchResult> {
        let started = Instant::now();
        let mut terms = req.terms.clone();
        match req.scope {
            InboxScope::All => {}
            InboxScope::Inbox => terms.push("system:inbox".into()),
            InboxScope::Archive => terms.push("system:archive".into()),
        }
        let mut matches = self.search_bitmap(
            &terms,
            req.file_domain.as_deref(),
            req.tag_domain.as_deref(),
        )?;
        if let Some(h) = hidden {
            matches -= h;
        }
        let total = matches.len();
        let limit = req.limit.clamp(1, 10_000);
        let ordered = self.order(&matches, req.sort, req.descending, req.seed)?;
        let ids: Vec<u32> = ordered
            .into_iter()
            .skip(req.offset)
            .take(limit)
            .map(|f| f.raw())
            .collect();
        Ok(SearchResult {
            total,
            offset: req.offset,
            limit,
            ids,
            elapsed_us: started.elapsed().as_micros() as u64,
        })
    }
}
