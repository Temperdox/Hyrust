//! Content rules: tags whose files some keys never see. A rule names tags
//! and who it applies to (users, everyone but admins, or specific keys);
//! the API turns the rules that apply to a caller into a bitmap of hidden
//! files and keeps those out of every answer.

use hyrust_api_types::{Change, ContentRules, RuleScope};
use hyrust_core::{FileId, Role};
use std::sync::Arc;

use roaring::RoaringBitmap;

use crate::{Library, LibraryError, Result};

/// What a caller may see: the role whose content rules apply to it, and
/// tags of its own whose files are hidden too (a key's, or those of a
/// role of the library's own making).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub level: Role,
    pub hide: Vec<String>,
}

impl View {
    /// What someone with this role sees, nothing more hidden.
    pub fn of(role: Role) -> Self {
        Self { level: role, hide: Vec::new() }
    }

    pub fn from_sees(sees: &hyrust_api_types::Sees) -> Self {
        Self { level: sees.level.role(), hide: sees.hide.clone() }
    }
}

/// What one list of hidden tags hid when the store was at `generation`.
pub(crate) struct HiddenEntry {
    tags: Vec<String>,
    generation: u64,
    files: Arc<RoaringBitmap>,
}

/// Lists of hidden tags remembered at once: one per kind of caller a rule
/// can name, with room to spare.
const HIDDEN_CACHE: usize = 16;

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

    /// The tags hidden from a caller with this view.
    pub fn hidden_tags_seen(&self, view: &View, key_prefix: Option<&str>) -> Result<Vec<String>> {
        let mut out = self.hidden_tags_for(view.level, key_prefix)?;
        if !view.hide.is_empty() {
            out.extend(view.hide.iter().cloned());
            out.sort();
            out.dedup();
        }
        Ok(out)
    }

    /// Hidden files for a caller with this view, or None when nothing is
    /// hidden from them.
    pub fn hidden_seen(&self, view: &View, key_prefix: Option<&str>) -> Result<Option<Arc<RoaringBitmap>>> {
        let tags = self.hidden_tags_seen(view, key_prefix)?;
        if tags.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.hidden_files_cached(&tags)?))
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

    /// [`Library::hidden_files`], remembered until the store next changes.
    /// Every request of a caller under a rule needs this set, a page of
    /// thumbnails asks for it dozens of times at once, and working it out
    /// is a search per tag and file domain. One caller works it out at a
    /// time and the rest wait for that answer. An answer is kept only when
    /// no commit was made or under way while it was worked out, so a file
    /// that has just come in is never missing from it.
    pub fn hidden_files_cached(&self, tags: &[String]) -> Result<Arc<RoaringBitmap>> {
        if tags.is_empty() {
            return Ok(Arc::new(RoaringBitmap::new()));
        }
        let mut cache = self.hidden_cache.lock().unwrap_or_else(|e| e.into_inner());
        let generation = self.store.generation();
        let settled = generation % 2 == 0;
        if settled
            && let Some(e) = cache.iter().find(|e| e.generation == generation && e.tags == tags)
        {
            return Ok(Arc::clone(&e.files));
        }
        let files = Arc::new(self.hidden_files(tags)?);
        if settled && self.store.generation() == generation {
            cache.retain(|e| e.generation == generation && e.tags != tags);
            if cache.len() >= HIDDEN_CACHE {
                cache.remove(0);
            }
            cache.push(HiddenEntry { tags: tags.to_vec(), generation, files: Arc::clone(&files) });
        }
        Ok(files)
    }

    /// Hidden files for a caller, or None when nothing is hidden from them.
    pub fn hidden_for(
        &self,
        role: Role,
        key_prefix: Option<&str>,
    ) -> Result<Option<Arc<RoaringBitmap>>> {
        let tags = self.hidden_tags_for(role, key_prefix)?;
        if tags.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.hidden_files_cached(&tags)?))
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
        self.visible_subset_seen(ids, &View::of(role), key_prefix)
    }

    /// The same for a caller with a view of its own.
    pub fn visible_subset_seen(&self, ids: &[u32], view: &View, key_prefix: Option<&str>) -> Result<Vec<u32>> {
        let tags = self.hidden_tags_seen(view, key_prefix)?;
        if tags.is_empty() {
            return Ok(ids.to_vec());
        }
        let has_complex = tags.iter().any(|t| t.contains('*') || t.to_ascii_lowercase().starts_with("system:"));
        if ids.len() > 32 || has_complex {
            let hidden = self.hidden_files_cached(&tags)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A file carrying these tags.
    fn file(lib: &Library, bytes: &[u8], tags: &[&str]) -> u32 {
        let id = lib.import_bytes(bytes.to_vec(), None, &Default::default()).unwrap().id;
        let service = lib.services().unwrap().into_iter().find(|s| s.kind == hyrust_core::ServiceKind::LocalTags).unwrap().id;
        let add = tags.iter().map(|t| hyrust_core::Tag::parse(t).unwrap()).collect();
        lib.edit_tags(FileId::new(id), service, &crate::TagEdit { add, remove: Vec::new() }).unwrap();
        id
    }

    fn hides(lib: &Library, tags: &[&str]) -> Vec<u32> {
        let tags: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
        lib.hidden_files(&tags).unwrap().iter().collect()
    }

    /// The keys page's "view files" field is a search: a key sees only
    /// files matching every term. It is kept as the hidden list with each
    /// term's sign turned over, so "source:e621" hides what lacks it and
    /// a wildcard works either way.
    #[test]
    fn a_hidden_list_with_exclusions_and_wildcards_keeps_a_key_to_a_search() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let fox = file(&lib, b"fox", &["source:e621", "species:fox"]);
        let wolf = file(&lib, b"wolf", &["source:e621", "rating:explicit", "species:wolf"]);
        let bare = file(&lib, b"bare", &["source:furaffinity"]);
        // "source:e621": every file without it is hidden
        assert_eq!(hides(&lib, &["-source:e621"]), vec![bare]);
        // "-rating:explicit": every file with it is hidden
        assert_eq!(hides(&lib, &["rating:explicit"]), vec![wolf]);
        // "species:*": every file with no species is hidden
        assert_eq!(hides(&lib, &["-species:*"]), vec![bare]);
        // "source:e621 -rating:explicit": only the fox is left
        let mut both = hides(&lib, &["-source:e621", "rating:explicit"]);
        both.sort_unstable();
        assert_eq!(both, vec![wolf, bare]);
        assert!(!both.contains(&fox));
    }
}
