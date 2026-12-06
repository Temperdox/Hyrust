//! Content rules: tags whose files some keys never see. A rule names tags
//! and who it applies to (users, everyone but admins, or specific keys);
//! the API turns the rules that apply to a caller into a bitmap of hidden
//! files and keeps those out of every answer.

use hyrust_api_types::{Change, ContentRules, RuleScope};
use hyrust_core::{FileId, Role};
use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};

const SETTINGS_KEY: &str = "content_rules";

impl Library {
    pub fn content_rules(&self) -> Result<ContentRules> {
        match self.store.read()?.setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str(&json)
                .map_err(|e| LibraryError::Invalid(format!("content rules are unreadable: {e}"))),
            None => Ok(ContentRules::default()),
        }
    }

    /// Replace the rules. Tags are trimmed and emptied-out rules dropped;
    /// a rule without an id gets one.
    pub fn set_content_rules(&self, mut rules: ContentRules) -> Result<ContentRules> {
        let mut next_id = rules.rules.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        for r in &mut rules.rules {
            r.name = r.name.trim().to_string();
            r.tags = r
                .tags
                .iter()
                .map(|t| t.trim().to_lowercase())
                .filter(|t| !t.is_empty())
                .collect();
            r.tags.sort();
            r.tags.dedup();
            if let RuleScope::Keys { prefixes } = &mut r.scope {
                prefixes.retain(|p| !p.trim().is_empty());
            }
            if r.id == 0 {
                r.id = next_id;
                next_id += 1;
            }
        }
        rules.rules.retain(|r| !r.tags.is_empty());
        let json =
            serde_json::to_string(&rules).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTINGS_KEY, &json)?;
        w.commit()?;
        self.emit(Change::ContentRulesChanged);
        Ok(rules)
    }

    /// The tags hidden from a caller: every rule whose scope covers the
    /// caller's role or key prefix.
    pub fn hidden_tags_for(&self, role: Role, key_prefix: Option<&str>) -> Result<Vec<String>> {
        let rules = self.content_rules()?;
        let mut out: Vec<String> = Vec::new();
        for r in rules.rules {
            let applies = match &r.scope {
                RuleScope::Users => !role.is_staff(),
                RuleScope::NonAdmins => !role.at_least(Role::Admin),
                RuleScope::Guests => role.is_guest_like(),
                RuleScope::Keys { prefixes } => {
                    key_prefix.is_some_and(|p| prefixes.iter().any(|x| x.eq_ignore_ascii_case(p)))
                }
            };
            if applies {
                out.extend(r.tags);
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Every file in any file domain that carries one of these tags, as
    /// displayed in all known tags (siblings and parents included).
    pub fn hidden_files(&self, tags: &[String]) -> Result<RoaringBitmap> {
        let mut hidden = RoaringBitmap::new();
        if tags.is_empty() {
            return Ok(hidden);
        }
        let domains: Vec<String> = self
            .services()?
            .into_iter()
            .filter(|s| {
                matches!(
                    s.kind,
                    hyrust_core::ServiceKind::LocalFiles
                        | hyrust_core::ServiceKind::Trash
                        | hyrust_core::ServiceKind::FileRepository
                )
            })
            .map(|s| s.id.raw().to_string())
            .collect();
        for tag in tags {
            for d in &domains {
                match self.search_bitmap(std::slice::from_ref(tag), Some(d), None) {
                    Ok(bm) => hidden |= bm,
                    // A tag that does not parse hides nothing.
                    Err(LibraryError::Invalid(_)) => {}
                    Err(LibraryError::Query(_)) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(hidden)
    }

    /// Hidden files for a caller, or None when nothing is hidden from them.
    pub fn hidden_for(
        &self,
        role: Role,
        key_prefix: Option<&str>,
    ) -> Result<Option<RoaringBitmap>> {
        let tags = self.hidden_tags_for(role, key_prefix)?;
        if tags.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.hidden_files(&tags)?))
    }
}

impl Library {
    /// The ids among `ids` this caller may see. Small lists are checked file
    /// by file through their displayed tags; large ones against the hidden
    /// bitmap. Used by the event stream, where a stale bitmap would leak a
    /// just-imported file.
    pub fn visible_subset(
        &self,
        ids: &[u32],
        role: Role,
        key_prefix: Option<&str>,
    ) -> Result<Vec<u32>> {
        let tags = self.hidden_tags_for(role, key_prefix)?;
        if tags.is_empty() {
            return Ok(ids.to_vec());
        }
        if ids.len() > 32 {
            let hidden = self.hidden_files(&tags)?;
            return Ok(ids
                .iter()
                .copied()
                .filter(|i| !hidden.contains(*i))
                .collect());
        }
        let read = self.store.read()?;
        let mut hidden_ids: Vec<hyrust_core::TagId> = Vec::new();
        for t in &tags {
            if let Ok(tag) = hyrust_core::Tag::parse(t)
                && let Some(id) = read.tag_id(&tag)?
            {
                hidden_ids.push(id);
            }
        }
        if hidden_ids.is_empty() {
            return Ok(ids.to_vec());
        }
        let services: Vec<hyrust_core::ServiceId> = read
            .services()?
            .into_iter()
            .filter(|s| s.kind.is_tag_domain())
            .map(|s| s.id)
            .collect();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let file = FileId::new(*id);
            let mut storage: Vec<hyrust_core::TagId> = Vec::new();
            for s in &services {
                storage.extend(read.file_tags(*s, file)?);
            }
            let shown = self.index.display_tags(&services, &storage)?;
            if !shown.iter().any(|t| hidden_ids.contains(t)) {
                out.push(*id);
            }
        }
        Ok(out)
    }
}

/// Drop hidden ids from a list, keeping order.
pub fn visible_ids(ids: &[FileId], hidden: Option<&RoaringBitmap>) -> Vec<FileId> {
    match hidden {
        Some(h) => ids
            .iter()
            .copied()
            .filter(|f| !h.contains(f.raw()))
            .collect(),
        None => ids.to_vec(),
    }
}

pub fn is_hidden(id: FileId, hidden: Option<&RoaringBitmap>) -> bool {
    hidden.is_some_and(|h| h.contains(id.raw()))
}
