//! Nexus's collections: named sets of games. A game in one has the tag
//! `collection:<name>`, so collections search, filter and hide like any
//! tag. A collection made with no game in it yet has no tag to live in,
//! so the names made by hand are kept as a setting too.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use hyrust_api_types::GameCollection;

use crate::nexus::clean_tag;
use crate::types::Change;
use crate::{Library, LibraryError, Result};

const NAMES_KEY: &str = "nexus_collections";

/// A collection's name as it is kept: the part after `collection:` of the
/// tag it makes (lower case, tidied as tags are).
fn name_of(raw: &str) -> Result<String> {
    let raw = raw.trim().replace('_', " ");
    let bad = || LibraryError::Invalid("a collection needs a name, with no colon in it".into());
    if raw.is_empty() || raw.contains(':') || raw.contains('*') || raw.chars().count() > 120 {
        return Err(bad());
    }
    let tag = clean_tag(&format!("collection:{raw}")).ok_or_else(bad)?;
    tag.strip_prefix("collection:").map(str::to_string).filter(|n| !n.is_empty()).ok_or_else(bad)
}

fn tag_of(name: &str) -> String {
    format!("collection:{name}")
}

impl Library {
    fn collection_names(&self) -> Result<BTreeSet<String>> {
        Ok(match self.store.read()?.setting(NAMES_KEY)? {
            Some(json) => serde_json::from_str(&json).unwrap_or_default(),
            None => BTreeSet::new(),
        })
    }

    fn put_collection_names(&self, names: &BTreeSet<String>) -> Result<()> {
        let json = serde_json::to_string(names).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(NAMES_KEY, &json)?;
        w.commit()?;
        Ok(())
    }

    /// The collections, by name, and how many games each has among those
    /// the caller can see. `empty_too`: with the ones made by hand that
    /// have no game (for those who can edit them).
    pub fn game_collections(&self, hidden: &[String], empty_too: bool) -> Result<Vec<GameCollection>> {
        let unseen: HashSet<u64> = self.games_hidden_by(hidden)?.into_iter().collect();
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        if empty_too {
            for n in self.collection_names()? {
                counts.insert(n, 0);
            }
        }
        for g in self.games_all()?.iter().filter(|g| !unseen.contains(&g.id)) {
            for t in &g.tags {
                if let Some(n) = t.strip_prefix("collection:") {
                    *counts.entry(n.replace('_', " ")).or_default() += 1;
                }
            }
        }
        Ok(counts.into_iter().map(|(name, games)| GameCollection { name, games }).collect())
    }

    /// Make a collection with no game in it yet. One of that name already
    /// is left as it is. Gives back the name as kept.
    pub fn create_game_collection(&self, name: &str) -> Result<String> {
        let name = name_of(name)?;
        let mut names = self.collection_names()?;
        if names.insert(name.clone()) {
            self.put_collection_names(&names)?;
            self.emit_by(Change::GamesChanged { ids: Vec::new() }, None);
        }
        Ok(name)
    }

    /// Put games in a collection (made if it is not there), or take them
    /// out. Games the caller cannot see are refused. Says how many changed.
    pub fn collect_games(&self, name: &str, ids: &[u64], add: bool, hidden: &[String]) -> Result<usize> {
        let name = name_of(name)?;
        let tag = tag_of(&name);
        for id in ids {
            self.game(*id, hidden)?;
        }
        if add {
            self.create_game_collection(&name)?;
        }
        let mut changed = 0;
        for id in ids {
            let (_, did) = self.update_game(*id, |g| {
                let has = g.tags.iter().position(|t| t.replace('_', " ") == tag);
                Ok(match (add, has) {
                    (true, None) => {
                        g.tags.push(tag.clone());
                        g.tags.sort();
                        true
                    }
                    (false, Some(_)) => {
                        g.tags.retain(|t| t.replace('_', " ") != tag);
                        g.positions.remove(&name);
                        true
                    }
                    _ => false,
                })
            })?;
            changed += usize::from(did);
        }
        Ok(changed)
    }

    /// Delete a collection: every game is taken out of it (the games stay)
    /// and its name is forgotten. Says how many games were in it.
    pub fn delete_game_collection(&self, name: &str) -> Result<usize> {
        let name = name_of(name)?;
        let tag = tag_of(&name);
        let ids: Vec<u64> = self.games_all()?.iter().filter(|g| g.tags.iter().any(|t| t.replace('_', " ") == tag)).map(|g| g.id).collect();
        let n = self.collect_games(&name, &ids, false, &[])?;
        let mut names = self.collection_names()?;
        if names.remove(&name) {
            self.put_collection_names(&names)?;
        }
        self.emit_by(Change::GamesChanged { ids: Vec::new() }, None);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{GameBody, GameSearch};

    #[test]
    fn collections_are_made_filled_emptied_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path().join("lib")).unwrap();
        let a = lib.add_game(&GameBody { title: Some("Lanterns".into()), tags: Some(vec!["collection:old ones".into()]), ..Default::default() }, None).unwrap();
        let b = lib.add_game(&GameBody { title: Some("Harbour".into()), tags: Some(vec!["secret".into()]), ..Default::default() }, None).unwrap();
        let list = |hidden: &[String], empty| lib.game_collections(hidden, empty).unwrap().into_iter().map(|c| (c.name, c.games)).collect::<Vec<_>>();

        // made empty: there for those who edit, not for the rest
        assert_eq!(lib.create_game_collection("  Play_Later ").unwrap(), "play later");
        assert_eq!(list(&[], true), [("old ones".to_string(), 1), ("play later".to_string(), 0)]);
        assert_eq!(list(&[], false), [("old ones".to_string(), 1)]);
        assert!(lib.create_game_collection("a:b").is_err() && lib.create_game_collection(" ").is_err());

        // filled: the games have its tag, and a search for it finds them
        assert_eq!(lib.collect_games("Play Later", &[a.id, b.id], true, &[]).unwrap(), 2);
        assert_eq!(lib.collect_games("play later", &[a.id], true, &[]).unwrap(), 0, "already in it");
        assert!(lib.game(b.id, &[]).unwrap().tags.contains(&"collection:play later".to_string()));
        let found = lib.search_games(&GameSearch { terms: vec!["collection:play_later".into()], ..Default::default() }, &[]).unwrap();
        assert_eq!(found.total, 2);
        // a game the caller cannot see is not counted, and cannot be put in
        let hidden = vec!["secret".to_string()];
        assert_eq!(list(&hidden, false), [("old ones".to_string(), 1), ("play later".to_string(), 1)]);
        assert!(lib.collect_games("new", &[b.id], true, &hidden).is_err());

        // one taken out; then the collection deleted: the games stay
        assert_eq!(lib.collect_games("play later", &[a.id], false, &[]).unwrap(), 1);
        assert_eq!(list(&[], true)[1], ("play later".to_string(), 1));
        assert_eq!(lib.delete_game_collection("play later").unwrap(), 1);
        assert_eq!(list(&[], true), [("old ones".to_string(), 1)]);
        assert_eq!(lib.games_all().unwrap().len(), 2);
        assert!(lib.game(a.id, &[]).unwrap().tags.contains(&"collection:old ones".to_string()));
    }
}
