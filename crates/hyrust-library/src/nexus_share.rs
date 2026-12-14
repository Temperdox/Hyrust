//! The game library as others see it on the booru: who sees it, and
//! which of the owner's own marks.
//!
//! The owner says, for the library and for each mark (bad, rating,
//! favourite, progress), who sees it (an [`Audience`]): everyone from a
//! role up, the owner's friends, their friends' friends, less anyone
//! named. A mark shows only to someone who also sees the library.
//!
//! What anyone else sees of a game is a [`SharedGame`]: what describes
//! it and where it is got from. Its archives, the folder, installs,
//! play time, notes and saves never leave through here, so nobody gets
//! the owner's copy of a game: they download it themselves, and keep its
//! page in their own library (`take_game`).
//!
//! Until the owner sets them, nobody else sees anything. Kept as the
//! setting `nexus_sharing`, as JSON.

use std::collections::{HashMap, HashSet};

use hyrust_api_types::{Audience, Game, GameSearch, GameSort, GamesAccess, NexusSharing, SharedGame, SharedGameCard, SharedGameList};
use hyrust_core::{Role, UserStatus};

use crate::{Library, LibraryError, Result};

const SETTING: &str = "nexus_sharing";
/// People one list may name.
const MAX_EXCEPT: usize = 500;

/// Who is looking.
#[derive(Clone, Debug)]
pub struct Viewer {
    pub user_id: Option<u32>,
    pub role: Role,
    /// The owner, or the one person at a Hyrust that takes no sign-in:
    /// sees everything.
    pub owner: bool,
}

/// The owner's friends, and those friends' friends (the friends among them).
struct Circle {
    friends: HashSet<u32>,
    further: HashSet<u32>,
}

fn admits(a: &Audience, v: &Viewer, circle: &Circle) -> bool {
    if v.owner {
        return true;
    }
    if let Some(id) = v.user_id
        && a.except.iter().any(|p| p.user_id == id)
    {
        return false;
    }
    if a.role.is_some_and(|r| r != Role::Bot && v.role != Role::Bot && v.role.at_least(r)) {
        return true;
    }
    let Some(id) = v.user_id else { return false };
    (a.friends && circle.friends.contains(&id)) || (a.friends_of_friends && circle.further.contains(&id))
}

impl Library {
    fn circle(&self, needed: bool) -> Result<Circle> {
        let mut circle = Circle { friends: HashSet::new(), further: HashSet::new() };
        if !needed {
            return Ok(circle);
        }
        let Some(owner) = self.owner()? else { return Ok(circle) };
        circle.friends = self.friend_ids(owner.id)?.into_iter().collect();
        circle.further = circle.friends.clone();
        for f in &circle.friends {
            circle.further.extend(self.friend_ids(*f)?);
        }
        circle.further.remove(&owner.id);
        Ok(circle)
    }

    /// The settings as kept, the names in them as the accounts are
    /// called now; accounts gone since are dropped.
    pub fn nexus_sharing(&self) -> Result<NexusSharing> {
        let mut s: NexusSharing = match self.store.read()?.setting(SETTING)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("the game library's sharing is unreadable: {e}")))?,
            None => NexusSharing::default(),
        };
        let names: HashMap<u32, String> = self.users()?.into_iter().filter(|u| u.status == UserStatus::Active).map(|u| (u.id, u.name)).collect();
        for a in [&mut s.library, &mut s.bad, &mut s.rating, &mut s.favourite, &mut s.progress] {
            a.except.retain_mut(|p| match names.get(&p.user_id) {
                Some(n) => {
                    p.name = n.clone();
                    true
                }
                None => false,
            });
        }
        Ok(s)
    }

    pub fn set_nexus_sharing(&self, mut s: NexusSharing) -> Result<NexusSharing> {
        let known: HashSet<u32> = self.users()?.into_iter().map(|u| u.id).collect();
        for a in [&mut s.library, &mut s.bad, &mut s.rating, &mut s.favourite, &mut s.progress] {
            if a.role.is_some_and(|r| matches!(r, Role::Bot | Role::Owner)) {
                return Err(LibraryError::Invalid("pick a role from guest to admin, or none".into()));
            }
            let mut seen = HashSet::new();
            a.except.retain(|p| known.contains(&p.user_id) && seen.insert(p.user_id));
            if a.except.len() > MAX_EXCEPT {
                return Err(LibraryError::Invalid(format!("a list names {MAX_EXCEPT} people at most")));
            }
        }
        let json = serde_json::to_string(&s).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTING, &json)?;
        w.commit()?;
        self.nexus_sharing()
    }

    /// What of the game library `v` sees.
    pub fn games_access(&self, v: &Viewer) -> Result<GamesAccess> {
        let s = self.nexus_sharing()?;
        let all = [&s.library, &s.bad, &s.rating, &s.favourite, &s.progress];
        let circle = self.circle(!v.owner && v.user_id.is_some() && all.iter().any(|a| a.friends || a.friends_of_friends))?;
        let library = admits(&s.library, v, &circle);
        let sees = |a: &Audience| library && admits(a, v, &circle);
        let owner = self.owner()?.map(|u| u.name).unwrap_or_default();
        Ok(GamesAccess { library, bad: sees(&s.bad), rating: sees(&s.rating), favourite: sees(&s.favourite), progress: sees(&s.progress), owner })
    }

    fn sees_library(&self, v: &Viewer) -> Result<GamesAccess> {
        let access = self.games_access(v)?;
        if !access.library {
            return Err(LibraryError::Forbidden("this game library is not shared with you".into()));
        }
        Ok(access)
    }

    /// The games `v` may see, found as the owner's search finds them;
    /// sorting and filters that would tell a hidden mark fall back.
    pub fn shared_games(&self, v: &Viewer, req: &GameSearch, hidden: &[String]) -> Result<SharedGameList> {
        let access = self.sees_library(v)?;
        let mut req = req.clone();
        req.sort = match req.sort {
            GameSort::Title | GameSort::Added | GameSort::Updated => req.sort,
            GameSort::Rating if access.rating => GameSort::Rating,
            _ => GameSort::Title,
        };
        req.favourites &= access.favourite;
        req.updates = false;
        let found = self.search_games(&req, hidden)?;
        let all = self.games_all()?;
        let by_id: HashMap<u64, &Game> = all.iter().map(|g| (g.id, g)).collect();
        let games = found
            .games
            .iter()
            .filter_map(|c| by_id.get(&c.id))
            .map(|g| SharedGameCard {
                id: g.id,
                title: g.title.clone(),
                cover: g.cover.clone(),
                developer: g.developers.first().cloned().unwrap_or_default(),
                engine: g.engine.clone(),
                version: g.version.clone(),
                sources: g.sources.iter().map(|s| s.url.clone()).collect(),
                bad: access.bad.then_some(g.disliked),
                rating: access.rating.then_some(g.rating),
                favourite: access.favourite.then_some(g.favourite),
                progress: access.progress.then(|| g.progress.clone()),
            })
            .collect();
        Ok(SharedGameList { total: found.total, offset: found.offset, games })
    }

    /// One game as `v` sees it.
    pub fn shared_game(&self, v: &Viewer, id: u64, hidden: &[String]) -> Result<SharedGame> {
        let access = self.sees_library(v)?;
        Ok(shared(&self.game(id, hidden)?, &access))
    }

    /// One of a shared game's pictures (its cover, banner or a
    /// screenshot), and its type.
    pub fn shared_game_image(&self, v: &Viewer, name: &str, hidden: &[String]) -> Result<(Vec<u8>, String)> {
        self.sees_library(v)?;
        let gone = || LibraryError::Invalid(format!("no picture {name}"));
        let id: u64 = name.split('-').next().and_then(|n| n.parse().ok()).ok_or_else(gone)?;
        let g = self.game(id, hidden)?;
        if !(g.cover == name || g.banner == name || g.screenshots.iter().any(|s| s == name)) {
            return Err(gone());
        }
        self.game_image_bytes(name)
    }
}

/// What anyone else sees of a game.
pub fn shared(g: &Game, access: &GamesAccess) -> SharedGame {
    SharedGame {
        id: g.id,
        title: g.title.clone(),
        developers: g.developers.clone(),
        description: g.description.clone(),
        engine: g.engine.clone(),
        category: g.category.clone(),
        tags: g.tags.clone(),
        cover: g.cover.clone(),
        banner: g.banner.clone(),
        screenshots: g.screenshots.clone(),
        sources: g.sources.clone(),
        links: g.links.clone(),
        releases: g.releases.clone(),
        version: g.version.clone(),
        bad: access.bad.then_some(g.disliked),
        rating: access.rating.then_some(g.rating),
        favourite: access.favourite.then_some(g.favourite),
        progress: access.progress.then(|| g.progress.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::Actor;
    use hyrust_api_types::{GameBody, GameRelease, GameSource, Person};

    #[test]
    fn a_taken_game_keeps_its_page_not_the_owners_marks() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let from = SharedGame {
            id: 77,
            title: "Meadowkeep".into(),
            tags: vec!["genre:farming".into(), "collection:olive's best".into()],
            cover: "77-cover-abc.png".into(),
            banner: "https://example.invalid/banner.png".into(),
            sources: vec![GameSource { url: "https://example.invalid/games/meadowkeep/".into(), ..GameSource::default() }],
            links: vec!["https://example.invalid/dl".into()],
            releases: vec![GameRelease { version: "0.3".into(), seen_ms: 5, ..GameRelease::default() }],
            version: "0.3".into(),
            bad: Some(true),
            rating: Some(5.0),
            progress: Some("finished".into()),
            ..SharedGame::default()
        };
        let first = lib.take_game(&from, None).unwrap();
        let g = &first.game;
        assert!(first.new);
        assert_eq!((g.progress.as_str(), g.disliked, g.rating, g.tags.clone()), ("not-started", false, 0.0, vec!["genre:farming".to_string()]));
        assert_eq!((g.cover.as_str(), g.banner.as_str()), ("", "https://example.invalid/banner.png"), "only web addresses come along");
        assert!(g.archives.is_empty() && g.install.is_none());
        // the same page again (spelled a little differently) adds nothing new
        let again = SharedGame { sources: vec![GameSource { url: "HTTPS://example.invalid/games/meadowkeep".into(), ..GameSource::default() }], releases: vec![GameRelease { version: "0.4".into(), seen_ms: 9, ..GameRelease::default() }], ..from };
        let second = lib.take_game(&again, None).unwrap();
        assert!(!second.new && second.game.id == g.id);
        assert_eq!(second.game.releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["0.4", "0.3"]);
        assert_eq!(lib.games_all().unwrap().len(), 1);
        let asked = ["https://example.invalid/games/meadowkeep".to_string(), "https://example.invalid/other".to_string()];
        assert_eq!(lib.games_having(&asked).unwrap(), [asked[0].clone()]);
    }

    #[test]
    fn who_sees_the_games_and_the_marks_is_the_owners_to_say() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let root = Actor { role: Role::Owner, name: "owner".into(), user_id: None };
        let mk = |name: &str, role: Role| lib.create_user(&root, name, "password1", role).unwrap().id;
        let (owner, ann, bea, cal, dee) = (mk("olive", Role::Owner), mk("ann", Role::User), mk("bea", Role::User), mk("cal", Role::User), mk("dee", Role::Moderator));
        let viewer = |id: u32, role: Role| Viewer { user_id: Some(id), role, owner: false };
        // ann is the owner's friend, bea ann's
        lib.befriend(owner, ann).unwrap();
        lib.befriend(ann, owner).unwrap();
        lib.befriend(bea, ann).unwrap();
        lib.befriend(ann, bea).unwrap();
        let game = lib
            .add_game(&GameBody { title: Some("Meadowkeep".into()), disliked: Some(true), rating: Some(4.0), notes: Some("secret".into()), ..Default::default() }, None)
            .unwrap();

        // nobody else, until the owner says
        assert!(!lib.games_access(&viewer(ann, Role::User)).unwrap().library);
        assert!(lib.shared_game(&viewer(ann, Role::User), game.id, &[]).is_err());
        assert!(lib.games_access(&Viewer { user_id: Some(owner), role: Role::Owner, owner: true }).unwrap().rating);

        let friends = Audience { friends: true, ..Audience::default() };
        let mut s = NexusSharing {
            library: Audience { friends_of_friends: true, role: Some(Role::Moderator), except: vec![Person { user_id: dee, name: String::new() }], ..friends.clone() },
            bad: Audience { friends_of_friends: true, ..friends.clone() },
            rating: friends.clone(),
            ..NexusSharing::default()
        };
        s = lib.set_nexus_sharing(s).unwrap();
        assert_eq!(s.library.except[0].name, "dee", "names are filled in");

        let a = lib.games_access(&viewer(ann, Role::User)).unwrap();
        assert!(a.library && a.bad && a.rating && !a.favourite && !a.progress);
        let b = lib.games_access(&viewer(bea, Role::User)).unwrap();
        assert!(b.library && b.bad && !b.rating, "a friend's friend sees what reaches that far");
        assert!(!lib.games_access(&viewer(cal, Role::User)).unwrap().library, "a stranger sees nothing");
        assert!(!lib.games_access(&viewer(dee, Role::Moderator)).unwrap().library, "named people are left out whatever their role");
        assert!(lib.games_access(&viewer(cal, Role::Admin)).unwrap().library, "the role lets others in");

        let seen = lib.shared_game(&viewer(bea, Role::User), game.id, &[]).unwrap();
        assert_eq!((seen.title.as_str(), seen.bad, seen.rating), ("Meadowkeep", Some(true), None));
        let json = serde_json::to_string(&seen).unwrap();
        assert!(!json.contains("secret"), "notes never leave");
        let list = lib.shared_games(&viewer(ann, Role::User), &GameSearch { sort: GameSort::PlayTime, ..GameSearch::default() }, &[]).unwrap();
        assert_eq!((list.total, list.games[0].rating), (1, Some(4.0)));
    }
}
