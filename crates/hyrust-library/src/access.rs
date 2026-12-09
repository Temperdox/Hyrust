//! Who may open which page of the booru, and which experiments are on.
//!
//! Each page has a lowest role that may open it: a guest's, an account
//! waiting for approval, a user's, a moderator's, an admin's or the
//! owner's. Devices (this computer's server, in the app) and Experiments
//! start at moderator; the rest at guest, as before. Experiments are
//! switched on or off for everyone.
//!
//! The owner always may change these; admins may while `editors` (the
//! lowest role that may, default admin) lets them. Only the owner changes
//! `editors`. The server keeps what it can to these rules itself (the
//! routes behind a page answer 403 to whoever may not open it); the apps
//! hide the buttons of what is closed to someone.
//!
//! Kept as the setting `page_access`, as JSON.

use hyrust_api_types::{AccessInfo, AccessRules, FeatureRule, PageRule};
use hyrust_core::Role;

use crate::accounts::Actor;
use crate::{Library, LibraryError, Result};

const SETTING: &str = "page_access";

/// The pages, in the rail's order, with their lowest role at first.
pub const PAGES: [(&str, &str, Role); 7] = [
    ("home", "home: new posts from what an account follows", Role::Guest),
    ("posts", "posts", Role::Guest),
    ("favourites", "favourites", Role::Guest),
    ("collections", "collections", Role::Guest),
    ("slideshow", "slideshow", Role::Guest),
    ("devices", "devices: this computer's server, in the app", Role::Moderator),
    ("experiments", "experiments", Role::Moderator),
];

/// The experiments: id, name, what it is, on at first.
pub const FEATURES: [(&str, &str, &str, bool); 3] = [
    ("presence", "Presence", "Who is here, away, busy or gone, and when they were last seen; one's own status and a few words.", true),
    ("messages", "Messages", "Direct messages between accounts, with read receipts.", true),
    ("ambient", "Ambient colour", "The booru's background takes the hue of the posts on screen, kept dark. While on, the server works out each file's colour in the background; each person turns it on in the booru's settings.", false),
];

fn defaults() -> AccessRules {
    AccessRules {
        pages: PAGES.iter().map(|(id, label, role)| PageRule { page: id.to_string(), role: *role, label: label.to_string() }).collect(),
        features: FEATURES.iter().map(|(id, name, about, on)| FeatureRule { id: id.to_string(), on: *on, name: name.to_string(), about: about.to_string() }).collect(),
        editors: Role::Admin,
    }
}

/// The rules with every known page and feature in them, in order: what is
/// stored, and the first setting for what is not (new pages, new features).
fn complete(stored: AccessRules) -> AccessRules {
    let d = defaults();
    AccessRules {
        pages: d.pages.into_iter().map(|p| PageRule { role: stored.pages.iter().find(|s| s.page == p.page).map_or(p.role, |s| s.role), ..p }).collect(),
        features: d.features.into_iter().map(|f| FeatureRule { on: stored.features.iter().find(|s| s.id == f.id).map_or(f.on, |s| s.on), ..f }).collect(),
        // the owner may always; never below admin
        editors: if stored.editors.at_least(Role::Admin) { stored.editors } else { Role::Admin },
    }
}

/// What the rules say, asked of the rules (`AccessRules` lives in the API
/// types).
pub trait Rules {
    fn role_for(&self, page: &str) -> Role;
    fn may_open(&self, role: Role, page: &str) -> bool;
    fn feature_on(&self, id: &str) -> bool;
}

impl Rules for AccessRules {
    /// The lowest role for a page; an unknown page is open to everyone.
    fn role_for(&self, page: &str) -> Role {
        self.pages.iter().find(|p| p.page == page).map_or(Role::Guest, |p| p.role)
    }

    fn may_open(&self, role: Role, page: &str) -> bool {
        role.at_least(self.role_for(page))
    }

    fn feature_on(&self, id: &str) -> bool {
        self.features.iter().any(|f| f.id == id && f.on)
    }
}

impl Library {
    pub fn access_rules(&self) -> Result<AccessRules> {
        let stored = match self.store.read()?.setting(SETTING)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("page access is unreadable: {e}")))?,
            None => defaults(),
        };
        Ok(complete(stored))
    }

    /// The rules and what they mean for someone with `role`.
    pub fn access_for(&self, role: Role) -> Result<AccessInfo> {
        self.access_for_pages(role, None)
    }

    /// The same for someone whose role of the library's own making names
    /// the pages it may open (`pages`), in place of what its rank may.
    pub fn access_for_pages(&self, role: Role, pages: Option<&[String]>) -> Result<AccessInfo> {
        let rules = self.access_rules()?;
        let open = rules.pages.iter().filter(|p| pages.map_or(role.at_least(p.role), |own| own.contains(&p.page))).map(|p| p.page.clone()).collect();
        let may_edit = role == Role::Owner || role.at_least(rules.editors);
        Ok(AccessInfo { rules, open, may_edit })
    }

    pub fn set_access_rules(&self, actor: &Actor, rules: AccessRules) -> Result<AccessRules> {
        let now = self.access_rules()?;
        if !(actor.role == Role::Owner || actor.role.at_least(now.editors)) {
            return Err(LibraryError::Forbidden("only the owner, and admins while the owner lets them, change who may open what".into()));
        }
        if rules.editors != now.editors && actor.role != Role::Owner {
            return Err(LibraryError::Forbidden("only the owner changes who may change these".into()));
        }
        let rules = complete(rules);
        let json = serde_json::to_string(&rules).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTING, &json)?;
        crate::reports::log(&mut w, actor, "access", "changed who may open which pages".into(), None)?;
        w.commit()?;
        Ok(rules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    fn actor(role: Role) -> Actor {
        Actor { role, name: "someone".into(), user_id: Some(1) }
    }

    #[test]
    fn devices_and_experiments_start_at_moderator() {
        let (_d, lib) = lib();
        let user = lib.access_for(Role::User).unwrap();
        assert!(user.open.contains(&"slideshow".to_string()) && !user.open.contains(&"devices".to_string()) && !user.open.contains(&"experiments".to_string()));
        assert!(!user.may_edit);
        let moderator = lib.access_for(Role::Moderator).unwrap();
        assert!(moderator.open.contains(&"experiments".to_string()));
        assert!(lib.access_rules().unwrap().feature_on("messages"));
    }

    #[test]
    fn admins_change_the_pages_and_only_the_owner_who_may() {
        let (_d, lib) = lib();
        let mut rules = lib.access_rules().unwrap();
        rules.pages.iter_mut().find(|p| p.page == "slideshow").unwrap().role = Role::User;
        rules.features.iter_mut().find(|f| f.id == "messages").unwrap().on = false;
        assert!(lib.set_access_rules(&actor(Role::Moderator), rules.clone()).is_err());
        let saved = lib.set_access_rules(&actor(Role::Admin), rules.clone()).unwrap();
        assert!(!saved.may_open(Role::Guest, "slideshow") && saved.may_open(Role::User, "slideshow"));
        assert!(!saved.feature_on("messages"));
        rules.editors = Role::Owner;
        assert!(lib.set_access_rules(&actor(Role::Admin), rules.clone()).is_err(), "only the owner says who may change these");
        lib.set_access_rules(&actor(Role::Owner), rules.clone()).unwrap();
        assert!(lib.set_access_rules(&actor(Role::Admin), rules).is_err(), "and then admins may not");
    }
}
