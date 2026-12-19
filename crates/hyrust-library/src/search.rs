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

/// The name that searches the files deleted for good, where a file domain's
/// goes: they are in none, only their records are left.
pub const DELETED: &str = "deleted";

impl Library {
    /// The matching set, unordered.
    pub fn search_bitmap(
        &self,
        terms: &[String],
        file_domain: Option<&str>,
        tag_domain: Option<&str>,
    ) -> Result<RoaringBitmap> {
        let gone = match file_domain {
            Some(DELETED) => Some(self.deleted_for_good()?.into_keys().collect::<RoaringBitmap>()),
            _ => None,
        };
        let fd = match file_domain {
            Some(s) if gone.is_none() => self.resolve_service(s)?,
            _ => self.my_files()?,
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
        let mut result = match gone {
            Some(files) => self.index.search_in(&query, files)?,
            None => self.index.search(&query)?,
        };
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
        self.order_first(matches, sort, descending, seed, None)
    }

    /// The first `want` files of [`Self::order`] (all for `None`): a
    /// numeric sort then reads only as far as it needs (see
    /// `ReadTxn::ordered_ids_first`). The others are cheap either way.
    pub fn order_first(
        &self,
        matches: &RoaringBitmap,
        sort: SortField,
        descending: bool,
        seed: Option<u64>,
        want: Option<usize>,
    ) -> Result<Vec<FileId>> {
        let want = want.unwrap_or(usize::MAX);
        Ok(match sort {
            SortField::Id => {
                if descending {
                    matches.iter().rev().take(want).map(FileId::new).collect()
                } else {
                    matches.iter().take(want).map(FileId::new).collect()
                }
            }
            SortField::Random => {
                let seed = seed.unwrap_or_else(hyrust_core::now_ms);
                let mut v: Vec<(u64, u32)> = matches
                    .iter()
                    .map(|id| (splitmix(seed ^ id as u64), id))
                    .collect();
                // only the first `want` need to be in order
                if want < v.len() {
                    v.select_nth_unstable(want);
                    v.truncate(want);
                }
                v.sort_unstable();
                v.into_iter().map(|(_, id)| FileId::new(id)).collect()
            }
            other => {
                let field = numeric(other).expect("numeric sort");
                self.store.read()?.ordered_ids_first(field, descending, matches, Some(want))?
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
        // only as many as this page reaches: the total is the match set's
        let ordered = if req.file_domain.as_deref() == Some(DELETED) && req.sort == SortField::ImportTime {
            // when each was deleted: the one just lost by mistake is first
            let mut at: Vec<(u64, u32)> = self.deleted_for_good()?.into_iter().filter(|(id, _)| matches.contains(*id)).map(|(id, at)| (at, id)).collect();
            at.sort_unstable();
            if req.descending {
                at.reverse();
            }
            at.into_iter().map(|(_, id)| FileId::new(id)).collect()
        } else {
            self.order_first(&matches, req.sort, req.descending, req.seed, Some(req.offset.saturating_add(limit)))?
        };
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
