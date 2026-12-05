//! Tags with optional namespaces.
//!
//! A tag is `namespace:subtag` or just `subtag`. Cleaning follows Hydrus so
//! that migrated tags and user input normalize identically: lowercase, trimmed,
//! control characters removed, internal whitespace collapsed to one space,
//! leading colons dropped, and the namespace is everything before the first
//! colon.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum TagError {
    #[error("tag is empty")]
    Empty,
    #[error("tag {0:?} has an empty subtag")]
    EmptySubtag(String),
}

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Tag {
    namespace: String,
    subtag: String,
}

impl Tag {
    /// Parse and clean a raw tag string.
    pub fn parse(raw: &str) -> Result<Self, TagError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TagError::Empty);
        }
        let stripped = trimmed.trim_start_matches(':');
        let (namespace, subtag) = match stripped.split_once(':') {
            Some((ns, sub)) => (clean_component(ns), clean_component(sub)),
            None => (String::new(), clean_component(stripped)),
        };
        if subtag.is_empty() {
            return Err(TagError::EmptySubtag(raw.to_string()));
        }
        Ok(Tag { namespace, subtag })
    }

    /// Build from already-separated parts. Both parts are cleaned.
    pub fn new(namespace: &str, subtag: &str) -> Result<Self, TagError> {
        let namespace = clean_component(namespace);
        let subtag = clean_component(subtag);
        if subtag.is_empty() {
            return Err(TagError::EmptySubtag(format!("{namespace}:{subtag}")));
        }
        Ok(Tag { namespace, subtag })
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub fn subtag(&self) -> &str {
        &self.subtag
    }

    pub fn is_namespaced(&self) -> bool {
        !self.namespace.is_empty()
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.namespace.is_empty() {
            f.write_str(&self.subtag)
        } else {
            write!(f, "{}:{}", self.namespace, self.subtag)
        }
    }
}

impl FromStr for Tag {
    type Err = TagError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Tag::parse(s)
    }
}

/// Lowercase, strip control characters, collapse whitespace, trim.
pub fn clean_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for ch in s.chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.extend(ch.to_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_namespaced() {
        let t = Tag::parse("  Character:Samus   Aran ").unwrap();
        assert_eq!(t.namespace(), "character");
        assert_eq!(t.subtag(), "samus aran");
        assert_eq!(t.to_string(), "character:samus aran");
    }

    #[test]
    fn parses_unnamespaced_and_strips_leading_colon() {
        let t = Tag::parse(":blue sky").unwrap();
        assert!(!t.is_namespaced());
        assert_eq!(t.to_string(), "blue sky");
    }

    #[test]
    fn subtag_keeps_extra_colons() {
        let t = Tag::parse("title:a:b:c").unwrap();
        assert_eq!(t.namespace(), "title");
        assert_eq!(t.subtag(), "a:b:c");
    }

    #[test]
    fn rejects_empty() {
        assert_eq!(Tag::parse("   "), Err(TagError::Empty));
        assert!(matches!(
            Tag::parse("creator:"),
            Err(TagError::EmptySubtag(_))
        ));
    }
}
