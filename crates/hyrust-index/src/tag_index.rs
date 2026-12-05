//! Compact string index over all tags for autocomplete and expansion.
//!
//! An FST maps every cleaned tag string to its id. Prefix queries run on the
//! automaton; namespace and wildcard expansion stream the matching range.

use fst::automaton::Str;
use fst::{Automaton, IntoStreamer, Map, MapBuilder, Streamer};
use hyrust_core::TagId;

use crate::glob::tag_glob;

pub struct TagIndex {
    map: Map<Vec<u8>>,
}

impl TagIndex {
    pub fn build(mut tags: Vec<(TagId, String)>) -> Result<Self, fst::Error> {
        tags.sort_by(|a, b| a.1.as_bytes().cmp(b.1.as_bytes()));
        tags.dedup_by(|a, b| a.1 == b.1);
        let mut builder = MapBuilder::memory();
        for (id, name) in &tags {
            builder.insert(name.as_bytes(), id.raw() as u64)?;
        }
        let map = Map::new(builder.into_inner()?)?;
        Ok(Self { map })
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Exact lookup.
    pub fn get(&self, name: &str) -> Option<TagId> {
        self.map.get(name.as_bytes()).map(|v| TagId::new(v as u32))
    }

    /// Every tag whose full string starts with `prefix`.
    pub fn with_prefix(&self, prefix: &str) -> Vec<(String, TagId)> {
        let mut out = Vec::new();
        let mut stream = self
            .map
            .search(Str::new(prefix).starts_with())
            .into_stream();
        while let Some((k, v)) = stream.next() {
            out.push((
                String::from_utf8_lossy(k).into_owned(),
                TagId::new(v as u32),
            ));
        }
        out
    }

    /// All tags in a namespace.
    pub fn with_namespace(&self, namespace: &str) -> Vec<TagId> {
        let prefix = format!("{}:", namespace.trim().to_lowercase());
        self.with_prefix(&prefix)
            .into_iter()
            .map(|(_, id)| id)
            .collect()
    }

    /// Tags matching a `*` pattern, by `tag_glob`'s rule (underscores and
    /// spaces alike, `male*` matching from the start of any word). A pattern
    /// without a namespace is matched against the subtag of every tag, so
    /// `sam*` finds `character:samus`; with one, against the subtags in that
    /// namespace (or, with a star in the namespace, the whole tag).
    pub fn glob(&self, pattern: &str) -> Vec<TagId> {
        let pattern = pattern.trim().to_lowercase();
        let mut out = Vec::new();
        match pattern.split_once(':') {
            Some((ns, sub)) if !ns.contains('*') => {
                let prefix = format!("{ns}:");
                for (name, id) in self.with_prefix(&prefix) {
                    if tag_glob(sub, &name[prefix.len()..]) {
                        out.push(id);
                    }
                }
            }
            namespaced => {
                let mut stream = self.map.stream();
                while let Some((k, v)) = stream.next() {
                    let name = String::from_utf8_lossy(k);
                    let text = match namespaced {
                        Some(_) => &name[..],
                        None => name.split_once(':').map(|(_, s)| s).unwrap_or(&name),
                    };
                    if tag_glob(&pattern, text) {
                        out.push(TagId::new(v as u32));
                    }
                }
            }
        }
        out
    }

    /// Autocomplete candidates. With a colon the prefix applies to the full
    /// string; without one it matches unnamespaced tags and any subtag.
    pub fn autocomplete(&self, prefix: &str) -> Vec<(String, TagId)> {
        let prefix = prefix.trim().to_lowercase();
        if prefix.is_empty() {
            return Vec::new();
        }
        if prefix.contains(':') {
            return self.with_prefix(&prefix);
        }
        let mut out = Vec::new();
        let mut stream = self.map.stream();
        while let Some((k, v)) = stream.next() {
            let name = String::from_utf8_lossy(k);
            let subtag = name.split_once(':').map(|(_, s)| s).unwrap_or(&name);
            if subtag.starts_with(&prefix) || name.starts_with(&prefix) {
                out.push((name.into_owned(), TagId::new(v as u32)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> TagIndex {
        TagIndex::build(vec![
            (TagId::new(1), "red".into()),
            (TagId::new(2), "species:cat".into()),
            (TagId::new(3), "species:dog".into()),
            (TagId::new(4), "creator:alice".into()),
            (TagId::new(5), "cat ears".into()),
        ])
        .unwrap()
    }

    #[test]
    fn prefix_and_namespace() {
        let idx = index();
        assert_eq!(idx.get("species:cat"), Some(TagId::new(2)));
        assert_eq!(idx.with_namespace("species").len(), 2);
        assert_eq!(idx.with_prefix("c").len(), 2);
    }

    #[test]
    fn glob_and_autocomplete() {
        let idx = index();
        let mut g = idx.glob("ca*");
        g.sort();
        assert_eq!(g, vec![TagId::new(2), TagId::new(5)]);
        assert_eq!(idx.glob("species:d*"), vec![TagId::new(3)]);
        // words and underscores: "ears*" is a word of "cat ears"
        assert_eq!(idx.glob("ears*"), vec![TagId::new(5)]);
        assert_eq!(idx.glob("cat_e*"), vec![TagId::new(5)]);
        assert_eq!(idx.glob("*:a*"), vec![TagId::new(4)]);
        let ac = idx.autocomplete("ca");
        assert_eq!(ac.len(), 2);
        assert_eq!(idx.autocomplete("species:c").len(), 1);
    }
}
