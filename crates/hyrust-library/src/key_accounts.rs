//! Keys that belong to an account.
//!
//! A key tied to an account acts as that account: its name, its role, its
//! profile, presence and messages, limited to what both the key and the
//! account may do. Three ways a key comes to belong to someone:
//!
//! - **The first key.** The key made with the library (`first-key.txt`) is
//!   the owner's, once someone claims ownership. Libraries from before
//!   2026-12-09 have their oldest key tied to the owner the first time this
//!   is asked (nothing else is changed, and the tie is kept).
//! - **Claiming ownership** with a key ties that key to the new owner.
//! - **Invite keys.** The owner (or an admin) makes one for a person: an
//!   account under that name, with no password, and a key tied to it. The
//!   person connects with the key in the access key field and is that
//!   account from then on.
//!
//! Keys tied to no one (a tagger's, a downloader's) act as before: as
//! themselves, with no account. The ties are a setting (`key_accounts`):
//! the first 16 hex characters of each key (8 bytes; the key itself is
//! never kept twice) and the account's id.

use std::collections::BTreeMap;

use hyrust_core::{Permission, Role, UserStatus};

use crate::accounts::{Actor, SessionUser, role_permissions};
use crate::{Library, LibraryError, Result};

const SETTING: &str = "key_accounts";
/// Keys from before keys were bots that stood as staff, and as what: the
/// first 16 hex characters of each and its role then. See `staff_keys`.
const STAFF: &str = "staff_keys";
/// The Hyrust Companion extension's key, by its first 16 hex characters.
const COMPANION: &str = "companion_key";
/// What the companion extension does: sends pages, links and images to be
/// imported and follows their job (import), puts a site's login cookies
/// here (cookies and network), and reads which files and urls the library
/// has, to mark posts already here or never here (search and view). It
/// sees everything: a file it could not see would be marked "you don't
/// have this", the answer that must always be sure.
pub const COMPANION_PERMISSIONS: [Permission; 3] = [Permission::SearchForAndFetchFiles, Permission::ImportAndDeleteFiles, Permission::ManageCookiesAndHeaders];

fn tag(key_hex: &str) -> String {
    key_hex.trim().to_ascii_lowercase().chars().take(16).collect()
}

/// What `account_for_key` found.
pub enum KeyAccount {
    /// The key belongs to no one.
    None,
    /// The key acts as this account.
    Account(SessionUser),
    /// The key belongs to an account that may not come in now (disabled,
    /// or waiting for approval).
    Closed,
}

/// An invite key, made: shown once.
pub struct Invite {
    pub user_id: u32,
    pub name: String,
    pub access_key: String,
}

/// A key that checked out, and the account it acts as, if it has one.
pub struct KeyHolder {
    pub record: hyrust_core::AccessKeyRecord,
    pub account: Option<SessionUser>,
    /// Tags of the key's own whose files it never sees (`roles`).
    pub hide: Vec<String>,
    /// The library has no owner yet and this key sees everything: until
    /// somebody claims the library, such a key is all there is to keep
    /// it with, so it stands as an admin (it is what claims ownership,
    /// and is the owner's from then on). Once there is an owner, a key
    /// of its own is a bot and never staff.
    pub keeper: bool,
    /// The key is from before keys were bots and stood as staff then: it
    /// still does, as this, until it is made a bot.
    pub staff: Option<Role>,
}

impl Library {
    /// Check a key and find whom it acts as. `None`: not a key here, or
    /// the key's account may not come in now (disabled, waiting).
    pub fn key_holder(&self, key_hex: &str) -> Result<Option<KeyHolder>> {
        let Some(record) = self.verify_access_key(key_hex)? else {
            return Ok(None);
        };
        Ok(match self.account_for_key(key_hex, &record.permissions)? {
            KeyAccount::None => {
                // (never the companion's key: it sees everything, but is a bot)
                let companion = self.store.read()?.setting(COMPANION)?.is_some_and(|t| t == tag(key_hex));
                let keeper = !companion && record.role == Role::Admin && !self.store.read()?.users()?.iter().any(|(_, u)| u.role == Role::Owner);
                let staff = self.staff_keys()?.get(&tag(key_hex)).copied();
                Some(KeyHolder { record, account: None, hide: self.key_hide(key_hex)?, keeper, staff })
            }
            KeyAccount::Account(u) => Some(KeyHolder { record, account: Some(u), hide: Vec::new(), keeper: false, staff: None }),
            KeyAccount::Closed => None,
        })
    }

    /// The keys that stand as staff because they did before keys were
    /// bots. A key of its own used to carry a role and act with it; now
    /// it is a bot and never staff. So that an update takes nothing away
    /// (the app someone manages their library with may connect with such
    /// a key), the first time this is asked of a library from before, its
    /// keys that are nobody's and had a moderator's or an admin's role are
    /// written down, and keep that standing until made bots
    /// (`make_key_bot`). A new library starts with none written.
    pub(crate) fn staff_keys(&self) -> Result<BTreeMap<String, Role>> {
        if let Some(json) = self.store.read()?.setting(STAFF)?.filter(|j| j != "null") {
            return serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("the staff keys are unreadable: {e}")));
        }
        let ties = self.ties_or_first()?;
        let mut staff = BTreeMap::new();
        for (key, r) in self.store.read()?.access_keys()? {
            let tag = tag(&hyrust_core::hash::encode_hex(&key));
            if matches!(r.role, Role::Moderator | Role::Admin) && !ties.contains_key(&tag) {
                staff.insert(tag, r.role);
            }
        }
        self.put_staff_keys(&staff)?;
        Ok(staff)
    }

    pub(crate) fn put_staff_keys(&self, staff: &BTreeMap<String, Role>) -> Result<()> {
        let json = serde_json::to_string(staff).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(STAFF, &json)?;
        w.commit()?;
        Ok(())
    }

    /// What is kept about a key by its first 16 characters (whose account
    /// it is, its hidden tags, its standing from before), moved to a new
    /// key that replaces it.
    pub(crate) fn move_key_settings(&self, old_hex: &str, new_hex: &str) -> Result<()> {
        let (old, new) = (tag(old_hex), tag(new_hex));
        let mut ties = self.ties_or_first()?;
        if let Some(id) = ties.remove(&old) {
            ties.insert(new.clone(), id);
            self.put_ties(&ties)?;
        }
        let mut staff = self.staff_keys()?;
        if let Some(role) = staff.remove(&old) {
            staff.insert(new.clone(), role);
            self.put_staff_keys(&staff)?;
        }
        if self.store.read()?.setting(COMPANION)?.as_deref() == Some(old.as_str()) {
            let mut w = self.store.write()?;
            w.put_setting(COMPANION, &new)?;
            w.commit()?;
        }
        self.move_key_hide(&old, &new)
    }

    /// The companion extension's key, as its first 16 hex characters, if
    /// one was made and is still there.
    pub fn companion_key_tag(&self) -> Result<Option<String>> {
        let Some(t) = self.store.read()?.setting(COMPANION)? else { return Ok(None) };
        let alive = self.store.read()?.access_keys()?.iter().any(|(k, _)| tag(&hyrust_core::hash::encode_hex(k)) == t);
        Ok(alive.then_some(t))
    }

    /// Make the companion extension's key (anew, if there was one): the
    /// permissions it needs, seeing everything. The whole key.
    pub fn make_companion_key(&self) -> Result<String> {
        let key = self.create_access_key("Hyrust Companion", &COMPANION_PERMISSIONS, Role::Admin)?;
        let mut w = self.store.write()?;
        w.put_setting(COMPANION, &tag(&key))?;
        w.commit()?;
        Ok(key)
    }

    /// Make the companion's key once, the first time a server starts on a
    /// library without one, so nobody has to choose its permissions. Once
    /// made (and even if later revoked) it is never made again by itself.
    /// True if it was made now.
    pub fn ensure_companion_key(&self) -> Result<bool> {
        if self.store.read()?.setting(COMPANION)?.is_some() {
            return Ok(false);
        }
        self.make_companion_key()?;
        Ok(true)
    }

    /// Make a key from before a bot like any other (by full key or a
    /// unique start of it). False: no such key, or it was one already.
    pub fn make_key_bot(&self, hex_or_prefix: &str) -> Result<bool> {
        let Some((matched, _)) = self.one_key(hex_or_prefix)? else { return Ok(false) };
        let key = hyrust_core::hash::encode_hex(&matched);
        let mut staff = self.staff_keys()?;
        if staff.remove(&tag(&key)).is_none() {
            return Ok(false);
        }
        self.put_staff_keys(&staff)?;
        Ok(true)
    }

    fn ties(&self) -> Result<Option<BTreeMap<String, u32>>> {
        match self.store.read()?.setting(SETTING)? {
            Some(json) => Ok(Some(serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("key ties are unreadable: {e}")))?)),
            None => Ok(None),
        }
    }

    fn put_ties(&self, ties: &BTreeMap<String, u32>) -> Result<()> {
        let json = serde_json::to_string(ties).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTING, &json)?;
        w.commit()?;
        Ok(())
    }

    /// The ties, made the first time they are asked for on a library that
    /// has an owner: its oldest key, the one made with it, is the owner's.
    fn ties_or_first(&self) -> Result<BTreeMap<String, u32>> {
        if let Some(t) = self.ties()? {
            return Ok(t);
        }
        let mut ties = BTreeMap::new();
        let Some(owner) = self.owner()? else {
            // no owner yet: nothing to tie, and asked again once there is one
            return Ok(ties);
        };
        // (the companion's key is never the owner's)
        let companion = self.store.read()?.setting(COMPANION)?;
        let first = self.store.read()?.access_keys()?.into_iter().filter(|(k, _)| companion.as_deref() != Some(tag(&hyrust_core::hash::encode_hex(k)).as_str())).min_by_key(|(_, r)| r.created_ms);
        if let Some((key, _)) = first {
            ties.insert(tag(&hyrust_core::hash::encode_hex(&key)), owner.id);
        }
        self.put_ties(&ties)?;
        Ok(ties)
    }

    /// Write the ties down now if they are not yet (see `ties_or_first`).
    pub fn settle_key_ties(&self) -> Result<()> {
        self.ties_or_first().map(|_| ())
    }

    /// Tie a key (full key or its 16-character start) to an account, or
    /// untie it with `None`.
    pub fn tie_key(&self, key_hex: &str, user: Option<u32>) -> Result<()> {
        let mut ties = self.ties_or_first()?;
        match user {
            Some(id) => {
                if self.store.read()?.user(id)?.is_none() {
                    return Err(LibraryError::Invalid(format!("there is no account {id}")));
                }
                ties.insert(tag(key_hex), id);
            }
            None => {
                ties.remove(&tag(key_hex));
            }
        }
        self.put_ties(&ties)
    }

    /// Whom a verified key acts as. `key_perms` are the key's own.
    pub fn account_for_key(&self, key_hex: &str, key_perms: &[Permission]) -> Result<KeyAccount> {
        let Some(&id) = self.ties_or_first()?.get(&tag(key_hex)) else {
            return Ok(KeyAccount::None);
        };
        let Some(u) = self.store.read()?.user(id)? else {
            // The account was removed: do not revive a tied key as standalone.
            return Ok(KeyAccount::Closed);
        };
        if u.status != UserStatus::Active {
            return Ok(KeyAccount::Closed);
        }
        let mut session = self.session_for(id, &u)?;
        session.permissions = key_perms.iter().copied().filter(|p| session.permissions.contains(p)).collect();
        Ok(KeyAccount::Account(session))
    }

    /// The account a key belongs to, by the key's listed prefix (8 hex
    /// characters), for the keys page.
    pub fn key_owners(&self) -> Result<BTreeMap<String, u32>> {
        Ok(self.ties_or_first()?.into_iter().map(|(t, id)| (t.chars().take(8).collect(), id)).collect())
    }

    /// Make an invite key: an account named `name` with `role` (user,
    /// moderator; admin from the owner) and no password, and a key tied
    /// to it with the role's permissions.
    pub fn invite_key(&self, actor: &Actor, name: &str, role: Role) -> Result<Invite> {
        match role {
            Role::User | Role::Moderator if actor.role.at_least(Role::Admin) => {}
            Role::Admin if actor.role == Role::Owner => {}
            Role::User | Role::Moderator | Role::Admin => return Err(LibraryError::Forbidden("only admins and the owner make invite keys, and only the owner one for an admin".into())),
            _ => return Err(LibraryError::Invalid("an invite key is for a user, a moderator or an admin".into())),
        }
        let user = self.create_user_without_password(name, role)?;
        let key = self.create_access_key(&format!("invite: {}", user.name), &role_permissions(role), role)?;
        self.tie_key(&key, Some(user.id))?;
        Ok(Invite { user_id: user.id, name: user.name, access_key: key })
    }
}

/// Revoke any access keys tied to `user_id` and drop their ties atomically
/// inside the caller's write transaction.
pub(crate) fn revoke_keys_for_user(w: &mut hyrust_store::WriteTxn, user_id: u32) -> Result<()> {
    let Some(json) = w.setting(SETTING)? else {
        return Ok(());
    };
    let mut ties: BTreeMap<String, u32> = serde_json::from_str(&json)
        .map_err(|e| LibraryError::Invalid(format!("key ties are unreadable: {e}")))?;
    let mut tags_to_revoke = Vec::new();
    ties.retain(|k, &mut v| {
        if v == user_id {
            tags_to_revoke.push(k.clone());
            false
        } else {
            true
        }
    });
    if tags_to_revoke.is_empty() {
        return Ok(());
    }
    for (key, _) in w.access_keys()? {
        let k_tag = tag(&hyrust_core::hash::encode_hex(&key));
        if tags_to_revoke.contains(&k_tag) {
            w.revoke_access_key(&key)?;
        }
    }
    let next = serde_json::to_string(&ties).map_err(|e| LibraryError::Invalid(e.to_string()))?;
    w.put_setting(SETTING, &next)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    fn admin() -> Actor {
        Actor { role: Role::Admin, name: "first".into(), user_id: None }
    }

    #[test]
    fn the_first_key_is_the_owners_and_the_others_are_their_own() {
        let (_d, lib) = lib();
        let first = lib.create_access_key("browser", &Permission::ALL, Role::Admin).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let tagger = lib.create_access_key("tagger", &[Permission::EditFileTags], Role::Admin).unwrap();
        // no owner yet: the key is its own
        assert!(matches!(lib.account_for_key(&first, &Permission::ALL).unwrap(), KeyAccount::None));
        let owner = lib.claim_owner(&admin(), "boss", "correct horse").unwrap();
        match lib.account_for_key(&first, &Permission::ALL).unwrap() {
            KeyAccount::Account(u) => {
                assert_eq!((u.id, u.name.as_str(), u.role), (owner.id, "boss", Role::Owner));
                assert_eq!(u.permissions.len(), Permission::ALL.len());
            }
            _ => panic!("the first key is the owner's"),
        }
        assert!(matches!(lib.account_for_key(&tagger, &[Permission::EditFileTags]).unwrap(), KeyAccount::None));
    }

    #[test]
    fn an_invite_key_is_its_persons_account() {
        let (_d, lib) = lib();
        let owner_actor = Actor { role: Role::Owner, name: "boss".into(), user_id: Some(1) };
        assert!(lib.invite_key(&Actor { role: Role::User, ..admin() }, "eve", Role::User).is_err());
        assert!(lib.invite_key(&admin(), "eve", Role::Admin).is_err(), "only the owner invites an admin");
        let inv = lib.invite_key(&owner_actor, "ann", Role::Moderator).unwrap();
        let rec = lib.verify_access_key(&inv.access_key).unwrap().unwrap();
        match lib.account_for_key(&inv.access_key, &rec.permissions).unwrap() {
            KeyAccount::Account(u) => assert_eq!((u.id, u.name.as_str(), u.role), (inv.user_id, "ann", Role::Moderator)),
            _ => panic!("the key is ann's"),
        }
        assert!(lib.key_owners().unwrap().values().any(|&id| id == inv.user_id));
    }
}
