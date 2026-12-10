//! Roles of the library's own making, and what a key of its own may see.
//!
//! The built-in roles are a ladder (guest, unverified, user, moderator,
//! admin, owner) and every check of standing asks "at least this rank".
//! A role made here stands at one of those ranks (`base`: user, moderator
//! or admin), so those checks keep working, and says for itself what it
//! may do (permissions), which booru pages it may open, and what it may
//! see. An account given one keeps `base` as its stored role.
//!
//! A key of its own (an agent's, a script's) has no role: it acts as a
//! bot. What it may do is its permissions; what it may see is a level
//! (whose content rules apply, kept in the key's record where a role used
//! to be) and tags of its own to hide (kept here).
//!
//! Roles are ranked, as on Discord: the list's order is the ranking, the
//! first the highest. An account may hold several; the highest it holds
//! decides what it may do, what it sees, its pages and its colour, and
//! its stored role is that role's rank. A role never stands above one of
//! a higher rank (a role at a user's rank below every moderator's, and
//! those below every admin's); within a rank they go in any order.
//!
//! The owner stands above every role, always: claiming the library makes
//! the account the owner, which nothing in the apps takes away or passes
//! on (only the command line on the server's own machine can, to recover
//! a lost account). Roles the owner wears are labels: their names and the
//! highest one's colour show, and nothing else changes.
//!
//! Kept as settings, as JSON: `custom_roles` (the roles, in their order),
//! `account_roles` (account id to the ids of its roles; before roles were
//! ranked, to one id), `key_hides` (a key's first 16 hex characters to its
//! hidden tags).

use std::collections::BTreeMap;

use hyrust_api_types::{Change, CustomRole, Sees, SeesLevel, UserInfo};
use hyrust_core::hash::encode_hex;
use hyrust_core::{Role, UserRecord, UserSource};

use crate::accounts::{Actor, SessionUser, effective_permissions};
use crate::{Library, LibraryError, Result};

const ROLES: &str = "custom_roles";
const ASSIGNED: &str = "account_roles";
const KEY_HIDES: &str = "key_hides";

/// Tags as they are kept: trimmed, lower case, sorted, once each.
pub fn tidy_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = tags.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
    out.sort();
    out.dedup();
    out
}

/// An account's roles as kept: one id from before roles were ranked, or
/// a list.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Held {
    One(u32),
    Many(Vec<u32>),
}

impl Held {
    fn ids(self) -> Vec<u32> {
        match self {
            Held::One(id) => vec![id],
            Held::Many(ids) => ids,
        }
    }
}

/// The rule of the ranking: higher ranks first, the order kept within a
/// rank.
fn ranked(roles: &mut [CustomRole]) {
    roles.sort_by_key(|r| std::cmp::Reverse(r.base.rank()));
}

fn tidy_sees(s: &Sees) -> Sees {
    Sees { level: s.level, hide: tidy_tags(&s.hide) }
}

impl Library {
    /// The level the server's log is written at, as last chosen.
    pub fn server_log_level(&self) -> Result<Option<String>> {
        self.json_setting("server_log_level")
    }

    pub fn set_server_log_level(&self, level: &str) -> Result<()> {
        self.put_json_setting("server_log_level", &Some(level))
    }

    fn json_setting<T: serde::de::DeserializeOwned + Default>(&self, key: &str) -> Result<T> {
        match self.store.read()?.setting(key)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("the setting {key} is unreadable: {e}"))),
            None => Ok(T::default()),
        }
    }

    fn put_json_setting<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let json = serde_json::to_string(value).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(key, &json)?;
        w.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------- roles

    /// The roles, highest first.
    pub fn custom_roles(&self) -> Result<Vec<CustomRole>> {
        let mut roles: Vec<CustomRole> = self.json_setting(ROLES)?;
        ranked(&mut roles);
        Ok(roles)
    }

    /// Each account's roles, as kept (an old single id read as a list).
    fn assigned(&self) -> Result<BTreeMap<u32, Vec<u32>>> {
        let kept: BTreeMap<u32, Held> = self.json_setting(ASSIGNED)?;
        Ok(kept.into_iter().map(|(u, h)| (u, h.ids())).filter(|(_, ids)| !ids.is_empty()).collect())
    }

    /// The roles an account holds, highest first.
    pub fn custom_roles_of(&self, user_id: u32) -> Result<Vec<CustomRole>> {
        let held = self.assigned()?.remove(&user_id).unwrap_or_default();
        Ok(self.custom_roles()?.into_iter().filter(|r| held.contains(&r.id)).collect())
    }

    /// The highest role an account holds: the one that decides.
    pub fn custom_role_of(&self, user_id: u32) -> Result<Option<CustomRole>> {
        Ok(self.custom_roles_of(user_id)?.into_iter().next())
    }

    /// The accounts (not the owner, not another service's) whose stored
    /// rank is not their highest role's, set right: after a role changed
    /// rank or was removed. Written by the caller, in its own write.
    fn unsettled(&self, roles: &[CustomRole], assigned: &BTreeMap<u32, Vec<u32>>) -> Result<Vec<(u32, UserRecord)>> {
        let r = self.store.read()?;
        let mut out = Vec::new();
        for (id, held) in assigned {
            let Some(top) = roles.iter().find(|x| held.contains(&x.id)) else { continue };
            if let Some(u) = r.user(*id)?
                && u.role != Role::Owner
                && u.role != top.base
                && matches!(u.source, UserSource::Local)
            {
                out.push((*id, UserRecord { role: top.base, ..u }));
            }
        }
        Ok(out)
    }

    /// Put the roles in a new order (every role, highest first). A role
    /// never goes above one of a higher rank; an admin moves only the
    /// roles below the admins' (the owner moves any).
    pub fn reorder_custom_roles(&self, actor: &Actor, order: &[u32]) -> Result<Vec<CustomRole>> {
        if !actor.role.at_least(Role::Admin) {
            return Err(LibraryError::Forbidden("only admins and the owner put roles in order".into()));
        }
        let roles = self.custom_roles()?;
        let mut sorted_ids = order.to_vec();
        sorted_ids.sort_unstable();
        let mut known: Vec<u32> = roles.iter().map(|r| r.id).collect();
        known.sort_unstable();
        if sorted_ids != known {
            return Err(LibraryError::Invalid("the order names every role once".into()));
        }
        let new: Vec<CustomRole> = order.iter().filter_map(|id| roles.iter().find(|r| r.id == *id).cloned()).collect();
        if let Some(w) = new.windows(2).find(|w| w[0].base.rank() < w[1].base.rank()) {
            return Err(LibraryError::Invalid(format!("{} stands at a {}'s rank and cannot go above {}, at a {}'s", w[0].name, w[0].base.name(), w[1].name, w[1].base.name())));
        }
        if actor.role != Role::Owner && new.iter().zip(&roles).any(|(a, b)| (a.base == Role::Admin || b.base == Role::Admin) && a.id != b.id) {
            return Err(LibraryError::Forbidden("only the owner moves a role at an admin's rank".into()));
        }
        let json = serde_json::to_string(&new).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(ROLES, &json)?;
        crate::reports::log(&mut w, actor, "accounts", "put the roles in a new order".into(), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        self.emit(Change::ContentRulesChanged);
        Ok(new)
    }

    /// Make a role (id 0) or change one. Admins and the owner; a role at
    /// an admin's rank only the owner. Changing a role's rank moves the
    /// accounts that have it.
    pub fn save_custom_role(&self, actor: &Actor, role: CustomRole) -> Result<CustomRole> {
        if !actor.role.at_least(Role::Admin) {
            return Err(LibraryError::Forbidden("only admins and the owner make roles".into()));
        }
        if !matches!(role.base, Role::User | Role::Moderator | Role::Admin) {
            return Err(LibraryError::Invalid("a role stands at a user's, a moderator's or an admin's rank".into()));
        }
        let mut roles = self.custom_roles()?;
        let was = roles.iter().find(|r| r.id == role.id).cloned();
        if role.id != 0 && was.is_none() {
            return Err(LibraryError::Invalid(format!("no role {}", role.id)));
        }
        if actor.role != Role::Owner && (role.base == Role::Admin || was.as_ref().is_some_and(|w| w.base == Role::Admin)) {
            return Err(LibraryError::Forbidden("only the owner makes or changes a role at an admin's rank".into()));
        }
        let name = role.name.trim().to_string();
        if name.is_empty() || name.chars().count() > 40 {
            return Err(LibraryError::Invalid("a role's name is 1 to 40 characters".into()));
        }
        if Role::parse(&name).is_some() || roles.iter().any(|r| r.id != role.id && r.name.eq_ignore_ascii_case(&name)) {
            return Err(LibraryError::Invalid(format!("there is already a role called {name}")));
        }
        let mut permissions = role.permissions.clone();
        permissions.sort();
        permissions.dedup();
        let pages = role.pages.as_ref().map(|p| crate::access::PAGES.iter().map(|(id, _, _)| id.to_string()).filter(|id| p.contains(id)).collect());
        let colour = match role.colour.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            None => None,
            Some(c) => {
                let hex = c.trim_start_matches('#');
                if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    return Err(LibraryError::Invalid(format!("a role's colour is #rrggbb, not {c}")));
                }
                Some(format!("#{}", hex.to_ascii_lowercase()))
            }
        };
        let saved = CustomRole {
            id: if role.id == 0 { roles.iter().map(|r| r.id).max().unwrap_or(0) + 1 } else { role.id },
            name,
            colour,
            base: role.base,
            permissions,
            pages,
            sees: role.sees.as_ref().map(tidy_sees),
        };
        // a new role, or one moved to another rank, goes to the foot of
        // its rank's roles
        match roles.iter().position(|r| r.id == saved.id) {
            Some(at) if roles[at].base == saved.base => roles[at] = saved.clone(),
            Some(at) => {
                roles.remove(at);
                roles.push(saved.clone());
            }
            None => roles.push(saved.clone()),
        }
        ranked(&mut roles);
        let json = serde_json::to_string(&roles).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        // who holds it as their highest now stands at its rank
        let movers = self.unsettled(&roles, &self.assigned()?)?;
        let mut w = self.store.write()?;
        w.put_setting(ROLES, &json)?;
        for (id, u) in &movers {
            w.put_user(*id, u)?;
        }
        let what = if was.is_some() { format!("changed the role {}", saved.name) } else { format!("made the role {}", saved.name) };
        crate::reports::log(&mut w, actor, "accounts", what, None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        self.emit(Change::ContentRulesChanged);
        Ok(saved)
    }

    /// Remove a role. The accounts that had it keep its rank as their
    /// built-in role.
    pub fn delete_custom_role(&self, actor: &Actor, id: u32) -> Result<bool> {
        if !actor.role.at_least(Role::Admin) {
            return Err(LibraryError::Forbidden("only admins and the owner remove roles".into()));
        }
        let mut roles = self.custom_roles()?;
        let Some(at) = roles.iter().position(|r| r.id == id) else { return Ok(false) };
        if roles[at].base == Role::Admin && actor.role != Role::Owner {
            return Err(LibraryError::Forbidden("only the owner removes a role at an admin's rank".into()));
        }
        let gone = roles.remove(at);
        let mut assigned = self.assigned()?;
        for held in assigned.values_mut() {
            held.retain(|r| *r != id);
        }
        assigned.retain(|_, held| !held.is_empty());
        // those with other roles stand at their highest's rank; those with
        // none keep the rank they had
        let movers = self.unsettled(&roles, &assigned)?;
        let roles_json = serde_json::to_string(&roles).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let assigned_json = serde_json::to_string(&assigned).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(ROLES, &roles_json)?;
        w.put_setting(ASSIGNED, &assigned_json)?;
        for (uid, u) in &movers {
            w.put_user(*uid, u)?;
        }
        crate::reports::log(&mut w, actor, "accounts", format!("removed the role {}", gone.name), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        self.emit(Change::ContentRulesChanged);
        Ok(true)
    }

    /// Give an account a role made here, or take its roles away
    /// (`None`): the one-role form, kept for older apps.
    pub fn set_custom_role(&self, actor: &Actor, user_id: u32, role: Option<u32>) -> Result<UserInfo> {
        self.set_custom_roles(actor, user_id, &role.into_iter().collect::<Vec<_>>())
    }

    /// The roles an account holds, set anew. Its rank becomes its highest
    /// role's (with none, it keeps the rank it has). Who may is who may
    /// give that rank (`set_user_role`): an admin gives and takes the
    /// roles below the admins', the owner any.
    ///
    /// The owner wears roles as labels: their names and colour show, and
    /// nothing else changes. They stay the owner, with every permission
    /// and every page, seeing everything (`session_for` never applies a
    /// role to the owner). Only the owner puts one on themselves.
    pub fn set_custom_roles(&self, actor: &Actor, user_id: u32, ids: &[u32]) -> Result<UserInfo> {
        let target = self.store.read()?.user(user_id)?.ok_or_else(|| LibraryError::Invalid(format!("no account {user_id}")))?;
        let roles = self.custom_roles()?;
        if let Some(id) = ids.iter().find(|id| !roles.iter().any(|r| r.id == **id)) {
            return Err(LibraryError::Invalid(format!("no role {id}")));
        }
        // kept highest first
        let held: Vec<u32> = roles.iter().map(|r| r.id).filter(|id| ids.contains(id)).collect();
        let mut info = if target.role == Role::Owner {
            if actor.role != Role::Owner || actor.user_id != Some(user_id) {
                return Err(LibraryError::Forbidden("only the owner gives themselves a role".into()));
            }
            crate::accounts::user_info(user_id, &target)
        } else {
            let had = self.assigned()?.remove(&user_id).unwrap_or_default();
            // an admin never takes away a role at an admin's rank either
            if actor.role != Role::Owner
                && roles.iter().any(|r| r.base == Role::Admin && had.contains(&r.id) != held.contains(&r.id))
            {
                return Err(LibraryError::Forbidden("only the owner gives or takes a role at an admin's rank".into()));
            }
            let rank = held.first().and_then(|top| roles.iter().find(|r| r.id == *top)).map_or(target.role, |r| r.base);
            self.change_rank(actor, user_id, rank)?
        };
        let mut assigned = self.assigned()?;
        if held.is_empty() {
            assigned.remove(&user_id);
        } else {
            assigned.insert(user_id, held.clone());
        }
        self.put_json_setting(ASSIGNED, &assigned)?;
        self.emit(Change::AccountsChanged);
        self.emit(Change::ContentRulesChanged);
        info.custom_role = held.first().copied();
        info.custom_roles = held;
        Ok(info)
    }

    /// An account's built-in role was set: it no longer has a role made
    /// here.
    pub(crate) fn forget_custom_role(&self, user_id: u32) -> Result<()> {
        let mut assigned = self.assigned()?;
        if assigned.remove(&user_id).is_some() {
            self.put_json_setting(ASSIGNED, &assigned)?;
        }
        Ok(())
    }

    /// The accounts' roles made here, highest first, for listing them.
    pub(crate) fn custom_role_ids(&self) -> Result<BTreeMap<u32, Vec<u32>>> {
        let order: Vec<u32> = self.custom_roles()?.iter().map(|r| r.id).collect();
        Ok(self.assigned()?.into_iter().map(|(u, held)| (u, order.iter().copied().filter(|id| held.contains(id)).collect::<Vec<_>>())).filter(|(_, held)| !held.is_empty()).collect())
    }

    /// An account as a caller: its role, what it may do, and what its
    /// role made here (if it has one) says of pages and of what it sees.
    /// Permissions another service set for the account stay as set.
    pub fn session_for(&self, id: u32, u: &UserRecord) -> Result<SessionUser> {
        let custom = if matches!(u.source, UserSource::Local) && u.role != Role::Owner { self.custom_role_of(id)?.filter(|r| r.base == u.role) } else { None };
        let permissions = match (&u.permissions, &custom) {
            (None, Some(r)) => r.permissions.clone(),
            _ => effective_permissions(u),
        };
        Ok(SessionUser { id, name: u.name.clone(), role: u.role, permissions, sees: custom.as_ref().and_then(|r| r.sees.clone()), pages: custom.and_then(|r| r.pages) })
    }

    // -------------------------------------------------- what a key sees

    fn key_hides(&self) -> Result<BTreeMap<String, Vec<String>>> {
        self.json_setting(KEY_HIDES)
    }

    /// The tags hidden from one key, by the key or its first 16 characters.
    pub fn key_hide(&self, key_hex: &str) -> Result<Vec<String>> {
        let tag: String = key_hex.trim().to_ascii_lowercase().chars().take(16).collect();
        Ok(self.key_hides()?.remove(&tag).unwrap_or_default())
    }

    /// What a key sees, from its record and its hidden tags.
    pub(crate) fn sees_of(&self, key: &[u8; 32], level: Role, hides: &BTreeMap<String, Vec<String>>) -> Sees {
        Sees { level: SeesLevel::of(level), hide: hides.get(&encode_hex(&key[..8])).cloned().unwrap_or_default() }
    }

    pub(crate) fn move_key_hide(&self, old_tag: &str, new_tag: &str) -> Result<()> {
        let mut hides = self.key_hides()?;
        if let Some(h) = hides.remove(old_tag) {
            hides.insert(new_tag.to_string(), h);
            self.put_json_setting(KEY_HIDES, &hides)?;
        }
        Ok(())
    }

    pub(crate) fn all_key_hides(&self) -> Result<BTreeMap<String, Vec<String>>> {
        self.key_hides()
    }

    /// Set what a key sees, by full key or unique prefix.
    pub fn set_access_key_sees(&self, hex_or_prefix: &str, sees: &Sees) -> Result<bool> {
        let needle = hex_or_prefix.trim().to_ascii_lowercase();
        let matches: Vec<[u8; 32]> = self.store.read()?.access_keys()?.into_iter().map(|(k, _)| k).filter(|k| encode_hex(k).starts_with(&needle)).collect();
        let [key] = matches[..] else { return Ok(false) };
        let sees = tidy_sees(sees);
        let mut hides = self.key_hides()?;
        let tag = encode_hex(&key[..8]);
        if sees.hide.is_empty() {
            hides.remove(&tag);
        } else {
            hides.insert(tag, sees.hide.clone());
        }
        let json = serde_json::to_string(&hides).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.set_access_key_role(&key, sees.level.role())?;
        w.put_setting(KEY_HIDES, &json)?;
        w.commit()?;
        self.emit(Change::ContentRulesChanged);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_core::Permission;

    fn lib() -> (tempfile::TempDir, Library, Actor) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        let owner = lib.claim_owner(&Actor::local(), "boss", "demo-password-1").unwrap();
        (dir, lib, Actor { role: Role::Owner, name: "boss".into(), user_id: Some(owner.id) })
    }

    fn role(name: &str, base: Role) -> CustomRole {
        CustomRole { id: 0, name: name.into(), colour: Some("#E91E63".into()), base, permissions: vec![Permission::SearchForAndFetchFiles, Permission::EditFileTags], pages: Some(vec!["posts".into(), "nonsense".into()]), sees: Some(Sees { level: SeesLevel::Guests, hide: vec![" Spoiler ".into(), "spoiler".into()] }) }
    }

    #[test]
    fn a_role_is_made_given_and_taken_away() {
        let (_d, lib, owner) = lib();
        let tagger = lib.save_custom_role(&owner, role("tagger", Role::User)).unwrap();
        assert_eq!((tagger.id, tagger.pages.clone(), tagger.sees.clone().unwrap().hide), (1, Some(vec!["posts".to_string()]), vec!["spoiler".to_string()]));
        assert_eq!(tagger.colour.as_deref(), Some("#e91e63"));
        assert!(lib.save_custom_role(&owner, CustomRole { colour: Some("red".into()), ..role("painter", Role::User) }).is_err(), "a colour is #rrggbb");
        assert!(lib.save_custom_role(&owner, role("Tagger", Role::User)).is_err(), "names are taken once");
        assert!(lib.save_custom_role(&owner, role("admin", Role::User)).is_err(), "not a built-in role's name");
        assert!(lib.save_custom_role(&owner, role("ghost", Role::Guest)).is_err());

        let ann = lib.create_user(&owner, "ann", "demo-password-1", Role::Moderator).unwrap();
        let given = lib.set_custom_role(&owner, ann.id, Some(tagger.id)).unwrap();
        assert_eq!((given.role, given.custom_role), (Role::User, Some(tagger.id)));
        let rec = lib.store.read().unwrap().user(ann.id).unwrap().unwrap();
        let session = lib.session_for(ann.id, &rec).unwrap();
        assert_eq!(session.permissions, vec![Permission::EditFileTags, Permission::SearchForAndFetchFiles]);
        assert_eq!((session.pages, session.sees.unwrap().level), (Some(vec!["posts".to_string()]), SeesLevel::Guests));
        assert_eq!(lib.users().unwrap().iter().find(|u| u.id == ann.id).unwrap().custom_role, Some(tagger.id));

        // the role moves rank: so does who has it
        lib.save_custom_role(&owner, CustomRole { base: Role::Moderator, ..tagger.clone() }).unwrap();
        assert_eq!(lib.user_info(ann.id).unwrap().unwrap().role, Role::Moderator);

        // a built-in role set by hand ends it
        lib.set_user_role(&owner, ann.id, Role::User).unwrap();
        assert_eq!(lib.user_info(ann.id).unwrap().unwrap().custom_role, None);
        let rec = lib.store.read().unwrap().user(ann.id).unwrap().unwrap();
        assert_eq!(lib.session_for(ann.id, &rec).unwrap().permissions, crate::accounts::role_permissions(Role::User));

        lib.set_custom_role(&owner, ann.id, Some(tagger.id)).unwrap();
        assert!(lib.delete_custom_role(&owner, tagger.id).unwrap());
        let after = lib.user_info(ann.id).unwrap().unwrap();
        assert_eq!((after.role, after.custom_role), (Role::Moderator, None));
    }

    /// Roles are ranked: the highest an account holds decides, and a
    /// role never stands above one of a higher rank.
    #[test]
    fn the_highest_role_held_decides_and_the_ranking_holds() {
        let (_d, lib, owner) = lib();
        let viewer = lib.save_custom_role(&owner, CustomRole { permissions: vec![Permission::SearchForAndFetchFiles], ..role("viewer", Role::User) }).unwrap();
        let tagger = lib.save_custom_role(&owner, role("tagger", Role::User)).unwrap();
        let curator = lib.save_custom_role(&owner, CustomRole { permissions: Permission::ALL.to_vec(), ..role("curator", Role::Admin) }).unwrap();
        let mods = lib.save_custom_role(&owner, role("mods", Role::Moderator)).unwrap();
        // made in any order, they stand by rank, in the order made within one
        let names = |lib: &Library| lib.custom_roles().unwrap().iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&lib), ["curator", "mods", "viewer", "tagger"]);

        // two roles: the higher one (tagger, once moved up) decides
        let ann = lib.create_user(&owner, "ann", "demo-password-1", Role::User).unwrap();
        let info = lib.set_custom_roles(&owner, ann.id, &[viewer.id, tagger.id]).unwrap();
        assert_eq!((info.custom_role, info.custom_roles.clone()), (Some(viewer.id), vec![viewer.id, tagger.id]));
        let session = |lib: &Library| {
            let rec = lib.store.read().unwrap().user(ann.id).unwrap().unwrap();
            lib.session_for(ann.id, &rec).unwrap()
        };
        assert_eq!(session(&lib).permissions, vec![Permission::SearchForAndFetchFiles]);
        lib.reorder_custom_roles(&owner, &[curator.id, mods.id, tagger.id, viewer.id]).unwrap();
        assert_eq!(session(&lib).permissions, vec![Permission::EditFileTags, Permission::SearchForAndFetchFiles]);
        assert_eq!(lib.user_info(ann.id).unwrap().unwrap().custom_roles, vec![tagger.id, viewer.id]);

        // a user's role never above a moderator's, nor every role named once
        assert!(lib.reorder_custom_roles(&owner, &[curator.id, tagger.id, mods.id, viewer.id]).is_err());
        assert!(lib.reorder_custom_roles(&owner, &[curator.id, mods.id, tagger.id]).is_err());

        // a higher role held lifts the rank; taking it off leaves the next one's
        lib.set_custom_roles(&owner, ann.id, &[tagger.id, mods.id]).unwrap();
        assert_eq!(lib.user_info(ann.id).unwrap().unwrap().role, Role::Moderator);
        lib.set_custom_roles(&owner, ann.id, &[tagger.id]).unwrap();
        assert_eq!(lib.user_info(ann.id).unwrap().unwrap().role, Role::User);

        // an admin: no admin's role to give, take or move
        let bob = lib.create_user(&owner, "bob", "demo-password-1", Role::Admin).unwrap();
        let admin = Actor { role: Role::Admin, name: "bob".into(), user_id: Some(bob.id) };
        assert!(lib.set_custom_roles(&admin, ann.id, &[curator.id]).is_err());
        assert!(lib.reorder_custom_roles(&admin, &[mods.id, curator.id, tagger.id, viewer.id]).is_err());
        lib.reorder_custom_roles(&admin, &[curator.id, mods.id, viewer.id, tagger.id]).unwrap();
        lib.set_custom_roles(&admin, ann.id, &[tagger.id, viewer.id]).unwrap();

        // a role moved to another rank goes to the foot of it, and its holders with it
        lib.save_custom_role(&owner, CustomRole { base: Role::Moderator, ..viewer.clone() }).unwrap();
        assert_eq!(names(&lib), ["curator", "mods", "viewer", "tagger"]);
        assert_eq!(lib.user_info(ann.id).unwrap().unwrap().role, Role::Moderator);
        // removed: the next one decides
        lib.delete_custom_role(&owner, viewer.id).unwrap();
        let after = lib.user_info(ann.id).unwrap().unwrap();
        assert_eq!((after.role, after.custom_roles), (Role::User, vec![tagger.id]));
    }

    /// Before roles were ranked an account held one role, kept as one id.
    #[test]
    fn a_role_kept_the_old_way_is_read() {
        let (_d, lib, owner) = lib();
        let tagger = lib.save_custom_role(&owner, role("tagger", Role::User)).unwrap();
        let ann = lib.create_user(&owner, "ann", "demo-password-1", Role::User).unwrap();
        lib.put_json_setting(ASSIGNED, &BTreeMap::from([(ann.id, tagger.id)])).unwrap();
        assert_eq!(lib.user_info(ann.id).unwrap().unwrap().custom_roles, vec![tagger.id]);
        assert_eq!(lib.custom_role_of(ann.id).unwrap().map(|r| r.id), Some(tagger.id));
    }

    /// The owner wears a role as a label: it shows, and takes nothing away.
    #[test]
    fn the_owner_wears_a_role_without_losing_anything() {
        let (_d, lib, owner) = lib();
        let narrow = lib.save_custom_role(&owner, CustomRole { permissions: vec![], pages: Some(vec![]), sees: Some(Sees { level: SeesLevel::Guests, hide: vec!["anything".into()] }), ..role("narrow", Role::User) }).unwrap();
        let given = lib.set_custom_role(&owner, owner.user_id.unwrap(), Some(narrow.id)).unwrap();
        assert_eq!((given.role, given.custom_role), (Role::Owner, Some(narrow.id)));
        let rec = lib.store.read().unwrap().user(owner.user_id.unwrap()).unwrap().unwrap();
        let session = lib.session_for(owner.user_id.unwrap(), &rec).unwrap();
        assert_eq!((session.role, session.sees, session.pages), (Role::Owner, None, None));
        assert_eq!(session.permissions.len(), Permission::ALL.len());
        // the role changed to another rank: the owner stays the owner
        lib.save_custom_role(&owner, CustomRole { base: Role::Moderator, ..narrow.clone() }).unwrap();
        assert_eq!(lib.store.read().unwrap().user(owner.user_id.unwrap()).unwrap().unwrap().role, Role::Owner);
        // nobody else puts a role on the owner
        let ann = lib.create_user(&owner, "ann", "demo-password-1", Role::Admin).unwrap();
        let admin = Actor { role: Role::Admin, name: "ann".into(), user_id: Some(ann.id) };
        assert!(lib.set_custom_role(&admin, owner.user_id.unwrap(), None).is_err());
        // and taken off again
        assert_eq!(lib.set_custom_role(&owner, owner.user_id.unwrap(), None).unwrap().custom_role, None);
    }

    #[test]
    fn only_staff_high_enough_make_roles() {
        let (_d, lib, owner) = lib();
        let admin = Actor { role: Role::Admin, name: "ada".into(), user_id: Some(77) };
        let moderator = Actor { role: Role::Moderator, name: "mo".into(), user_id: Some(78) };
        assert!(lib.save_custom_role(&moderator, role("helper", Role::User)).is_err());
        assert!(lib.save_custom_role(&admin, role("deputy", Role::Admin)).is_err(), "only the owner makes a role at an admin's rank");
        let helper = lib.save_custom_role(&admin, role("helper", Role::Moderator)).unwrap();
        let deputy = lib.save_custom_role(&owner, role("deputy", Role::Admin)).unwrap();
        assert!(lib.delete_custom_role(&admin, deputy.id).is_err());
        assert!(lib.delete_custom_role(&admin, helper.id).unwrap());
    }

    /// A library from before keys were bots: its keys that stood as staff
    /// still do after the update, until made bots; keys made since never.
    #[test]
    fn keys_from_before_keep_their_standing_until_made_bots() {
        let (_d, lib, _owner) = lib();
        let first = lib.create_access_key("first", &Permission::ALL, Role::Admin).unwrap();
        let old_admin = lib.create_access_key("my app", &Permission::ALL, Role::Admin).unwrap();
        let old_user = lib.create_access_key("friend", &[Permission::SearchForAndFetchFiles], Role::User).unwrap();
        // as the library was before the update: nothing written down yet
        let mut w = lib.store.write().unwrap();
        w.put_setting("staff_keys", "null").unwrap();
        w.commit().unwrap();
        // the oldest key is the owner's; the other admin key stands as it did
        let holder = |k: &str| lib.key_holder(k).unwrap().unwrap();
        assert!(holder(&first).account.is_some() && holder(&first).staff.is_none());
        assert_eq!((holder(&old_admin).staff, holder(&old_user).staff), (Some(Role::Admin), None));
        let listed = |name: &str| lib.access_keys().unwrap().into_iter().find(|k| k.name == name).unwrap().staff;
        assert_eq!((listed("first"), listed("my app"), listed("friend")), (None, Some(Role::Admin), None));
        // a key made since is a bot, whatever it may see
        let new = lib.create_access_key("agent", &Permission::ALL, Role::Admin).unwrap();
        assert_eq!(holder(&new).staff, None);
        // made a bot, once
        assert!(lib.make_key_bot(&old_admin[..8]).unwrap());
        assert!(!lib.make_key_bot(&old_admin[..8]).unwrap());
        assert_eq!(holder(&old_admin).staff, None);
    }

    /// The companion extension's key: made once, with what it needs, seeing
    /// everything, never the owner's and never an admin; made anew on asking.
    #[test]
    fn the_companion_key_is_made_once_with_what_it_needs() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        // the first key is made first (it becomes the owner's), then the companion's
        let first = lib.create_access_key("first", &Permission::ALL, Role::Admin).unwrap();
        assert!(lib.ensure_companion_key().unwrap());
        assert!(!lib.ensure_companion_key().unwrap(), "made once");
        let listed = lib.access_keys().unwrap();
        let c = listed.iter().find(|k| k.companion).unwrap();
        assert_eq!((c.name.as_str(), c.sees.level), ("Hyrust Companion", SeesLevel::Everything));
        assert_eq!(c.permissions.len(), crate::key_accounts::COMPANION_PERMISSIONS.len());
        // no owner yet: the first key keeps the library, the companion's does not
        let hex = lib.reveal_access_key(&c.key_prefix).unwrap().unwrap();
        assert!(!lib.key_holder(&hex).unwrap().unwrap().keeper);
        assert!(lib.key_holder(&first).unwrap().unwrap().keeper);
        // revoked, it is not made again by itself; made on asking, still the companion's
        assert!(lib.revoke_access_key(&c.key_prefix).unwrap());
        assert!(!lib.ensure_companion_key().unwrap());
        assert!(!lib.access_keys().unwrap().iter().any(|k| k.companion));
        let again = lib.make_companion_key().unwrap();
        // regenerated, the new key is the companion's
        let renewed = lib.regenerate_access_key(&again).unwrap().unwrap();
        let c = lib.access_keys().unwrap().into_iter().find(|k| k.companion).unwrap();
        assert!(renewed.starts_with(&c.key_prefix));
        // claimed with the first key: that key is the owner's, the companion's nobody's
        let owner = lib.claim_owner(&Actor::local(), "boss", "demo-password-1").unwrap();
        lib.tie_key(&first, Some(owner.id)).unwrap();
        let keys = lib.access_keys().unwrap();
        assert_eq!(keys.iter().find(|k| k.companion).unwrap().account, None);
        assert_eq!(keys.iter().find(|k| k.name == "first").unwrap().account.as_deref(), Some("boss"));
    }

    #[test]
    fn a_key_sees_what_it_is_set_to() {
        let (_d, lib, _owner) = lib();
        let key = lib.create_access_key("tagger", &[Permission::EditFileTags], Role::Admin).unwrap();
        let listed = |lib: &Library| lib.access_keys().unwrap().into_iter().find(|k| k.name == "tagger").unwrap();
        assert_eq!(listed(&lib).sees, Sees { level: SeesLevel::Everything, hide: vec![] });
        assert!(lib.set_access_key_sees(&key[..8], &Sees { level: SeesLevel::Guests, hide: vec!["Secret".into()] }).unwrap());
        assert_eq!(listed(&lib).sees, Sees { level: SeesLevel::Guests, hide: vec!["secret".into()] });
        assert_eq!(lib.key_hide(&key).unwrap(), vec!["secret".to_string()]);
        assert!(!lib.set_access_key_sees("zz", &Sees::default()).unwrap());
    }
}
