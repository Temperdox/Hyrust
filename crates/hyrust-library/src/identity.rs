//! Accounts that another service vouches for: a trusted reverse proxy, an
//! OpenID Connect provider, or a service pushing users and roles through
//! the sync API. The service decides the role (through a group map the
//! owner sets, capped at admin: the owner is always a local account), so
//! such accounts' roles cannot be changed here.
//!
//! An outside account never takes over a local one: if its name is taken
//! by an account from elsewhere, it gets a suffixed name (`ann-2`).

use hyrust_api_types::{Change, IdentitySettings, RoleMap, SyncReport, SyncRequest};
use hyrust_core::{Permission, Role, UserRecord, UserSource, UserStatus, now_ms};

use crate::accounts::{Actor, role_permissions, valid_name};
use crate::{Library, LibraryError, Result};

const SETTINGS_KEY: &str = "identity";

/// The role a set of groups gives, or None when the map requires a group
/// and none matched. Group names compare without case.
pub fn role_from_groups(map: &RoleMap, groups: &[String]) -> Option<Role> {
    let has = |list: &[String]| list.iter().any(|g| groups.iter().any(|x| x.trim().eq_ignore_ascii_case(g.trim())));
    if has(&map.admins) {
        Some(Role::Admin)
    } else if has(&map.moderators) {
        Some(Role::Moderator)
    } else if has(&map.users) || !map.require_group {
        Some(Role::User)
    } else {
        None
    }
}

/// A name another service gave, made into a valid account name.
fn clean_name(hint: &str) -> String {
    let base: String = hint
        .trim()
        .split('@')
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' })
        .take(28)
        .collect();
    if base.len() >= 3 { base } else { format!("user_{base}") }
}

/// Whether two sources name the same outside identity (the account's own
/// name may differ, when it had to be suffixed).
fn same_source(a: &UserSource, b: &UserSource) -> bool {
    match (a, b) {
        (UserSource::Oidc { issuer: i1, subject: s1 }, UserSource::Oidc { issuer: i2, subject: s2 }) => i1 == i2 && s1 == s2,
        (UserSource::Proxy { name: x }, UserSource::Proxy { name: y }) => x.eq_ignore_ascii_case(y),
        (UserSource::Sync { source: s1, name: n1 }, UserSource::Sync { source: s2, name: n2 }) => s1 == s2 && n1.eq_ignore_ascii_case(n2),
        _ => false,
    }
}

/// Where the server's proof secret is kept (`Library::proof_secret`).
const PROOF_KEY: &str = "server_proof";

impl Library {
    /// The secret this server proves itself with, made the first time it is
    /// asked and kept from then on: the owner's app is given it over the
    /// address it trusts, and asks a home network address to prove it holds
    /// it before sending a password or token there.
    pub fn proof_secret(&self) -> Result<[u8; 32]> {
        let parse = |json: &str| -> Option<[u8; 32]> {
            let hex: String = serde_json::from_str(json).ok()?;
            let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
            bytes.try_into().ok()
        };
        if let Some(json) = self.store.read()?.setting(PROOF_KEY)?
            && let Some(key) = parse(&json)
        {
            return Ok(key);
        }
        let mut w = self.store.write()?;
        // another asker may have made it meanwhile
        if let Some(json) = w.setting(PROOF_KEY)?
            && let Some(key) = parse(&json)
        {
            return Ok(key);
        }
        let key: [u8; 32] = rand::random();
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        w.put_setting(PROOF_KEY, &serde_json::to_string(&hex).map_err(|e| LibraryError::Invalid(e.to_string()))?)?;
        w.commit()?;
        Ok(key)
    }

    /// The identity settings with the OpenID Connect secret blanked out.
    pub fn identity_settings(&self) -> Result<IdentitySettings> {
        let mut s = self.identity_settings_secret()?;
        s.oidc.has_secret = !s.oidc.client_secret.is_empty();
        s.oidc.client_secret.clear();
        Ok(s)
    }

    /// The identity settings as stored, secret included (for signing in).
    pub fn identity_settings_secret(&self) -> Result<IdentitySettings> {
        match self.store.read()?.setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| LibraryError::Invalid(format!("identity settings are unreadable: {e}"))),
            None => Ok(IdentitySettings::default()),
        }
    }

    /// Only the owner decides which services vouch for accounts: whoever
    /// controls them controls who is an admin.
    pub fn set_identity_settings(&self, actor: &Actor, mut s: IdentitySettings) -> Result<IdentitySettings> {
        if actor.role != Role::Owner {
            return Err(LibraryError::Forbidden("only the owner changes where accounts come from".into()));
        }
        if s.oidc.client_secret.is_empty() {
            s.oidc.client_secret = self.identity_settings_secret()?.oidc.client_secret;
        }
        s.oidc.has_secret = false;
        s.oidc.issuer = s.oidc.issuer.trim().trim_end_matches('/').to_string();
        s.oidc.public_url = s.oidc.public_url.trim().trim_end_matches('/').to_string();
        s.oidc.booru_url = s.oidc.booru_url.trim().trim_end_matches('/').to_string();
        if s.oidc.enabled && (s.oidc.issuer.is_empty() || s.oidc.client_id.trim().is_empty() || s.oidc.public_url.is_empty()) {
            return Err(LibraryError::Invalid("OpenID Connect needs an issuer, a client id and this server's public URL".into()));
        }
        for t in &s.proxy.trusted {
            if crate::identity::parse_net(t).is_none() {
                return Err(LibraryError::Invalid(format!("{t:?} is not an address or CIDR range")));
            }
        }
        if s.proxy.enabled && s.proxy.trusted.is_empty() {
            return Err(LibraryError::Invalid("trusting proxy headers needs the proxy's address".into()));
        }
        for src in &mut s.sync {
            src.name = src.name.trim().to_string();
            src.key_prefix = src.key_prefix.trim().to_ascii_lowercase();
            if src.name.is_empty() || src.key_prefix.len() < 8 {
                return Err(LibraryError::Invalid("a sync source needs a name and its key's 8-character prefix".into()));
            }
            if src.max_role.at_least(Role::Owner) || src.max_role.is_guest_like() {
                src.max_role = Role::Admin;
            }
        }
        let json = serde_json::to_string(&s).map_err(|e| LibraryError::Invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTINGS_KEY, &json)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        self.identity_settings()
    }

    /// Find or make the account another service vouches for, with the role
    /// (and permissions) it says, and return it. Disabled accounts stay
    /// disabled: the service decides roles, an admin here still decides
    /// who is shut out.
    pub fn external_user(
        &self,
        source: UserSource,
        name_hint: &str,
        role: Role,
        permissions: Option<Vec<Permission>>,
    ) -> Result<(u32, UserRecord)> {
        let role = if role.at_least(Role::Owner) { Role::Admin } else if role.is_guest_like() { Role::User } else { role };
        let name = clean_name(name_hint);
        let mut w = self.store.write()?;
        let existing = self
            .store
            .read()?
            .users()?
            .into_iter()
            .find(|(_, u)| same_source(&source, &u.source));
        let (id, rec) = match existing {
            Some((id, mut u)) => {
                if u.role != role || u.permissions != permissions {
                    u.role = role;
                    u.permissions = permissions;
                    w.put_user(id, &u)?;
                }
                (id, u)
            }
            None => {
                let mut candidate = name.clone();
                let mut n = 2;
                while w.user_id_by_name(&candidate)?.is_some() {
                    candidate = format!("{name}-{n}");
                    n += 1;
                }
                valid_name(&candidate)?;
                let rec = UserRecord {
                    name: candidate,
                    password_hash: None,
                    role,
                    status: UserStatus::Active,
                    source,
                    created_ms: now_ms(),
                    last_login_ms: None,
                    invite: None,
                    permissions,
                    recovery_hash: None,
                };
                let id = w.allocate_user_id()?;
                w.put_user(id, &rec)?;
                (id, rec)
            }
        };
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok((id, rec))
    }

    /// Accounts pushed by another service. The calling key must be the one
    /// the owner registered for `req.source`; roles are capped at its
    /// maximum and permissions at what that role allows.
    pub fn sync_users(&self, key_prefix: Option<&str>, req: &SyncRequest) -> Result<SyncReport> {
        let settings = self.identity_settings_secret()?;
        let Some(src) = settings.sync.iter().find(|s| s.name == req.source.trim()) else {
            return Err(LibraryError::Forbidden(format!("no sync source named {:?}", req.source)));
        };
        if key_prefix.is_none_or(|p| !p.eq_ignore_ascii_case(&src.key_prefix)) {
            return Err(LibraryError::Forbidden(format!("this key is not the one registered for {:?}", src.name)));
        }
        let cap = src.max_role;
        let allowed = role_permissions(cap);
        let mut report = SyncReport::default();
        let mut kept: Vec<String> = Vec::new();
        for u in &req.users {
            let role = if u.role.rank() > cap.rank() { cap } else { u.role };
            if role.is_guest_like() || role == Role::Owner {
                report.skipped.push(format!("{}: guest and owner are not synced roles", u.name));
                continue;
            }
            let perms = u.permissions.as_ref().map(|p| p.iter().copied().filter(|x| allowed.contains(x)).collect::<Vec<_>>());
            let source = UserSource::Sync { source: src.name.clone(), name: u.name.trim().to_string() };
            let before = self.store.read()?.users()?.iter().any(|(_, r)| same_source(&source, &r.source));
            match self.external_user(source, &u.name, role, perms) {
                Ok((id, rec)) => {
                    kept.push(rec.name.to_lowercase());
                    if before { report.updated += 1 } else { report.created += 1 }
                    let want = if u.disabled { UserStatus::Disabled } else { UserStatus::Active };
                    if rec.status != want {
                        let mut w = self.store.write()?;
                        w.put_user(id, &UserRecord { status: want, ..rec })?;
                        if u.disabled {
                            w.delete_sessions_of(id)?;
                        }
                        w.commit()?;
                    }
                }
                Err(e) => report.skipped.push(format!("{}: {e}", u.name)),
            }
        }
        if req.prune {
            let gone: Vec<u32> = self
                .store
                .read()?
                .users()?
                .into_iter()
                .filter(|(_, r)| matches!(&r.source, UserSource::Sync { source, .. } if *source == src.name) && !kept.contains(&r.name.to_lowercase()))
                .map(|(id, _)| id)
                .collect();
            let mut w = self.store.write()?;
            for id in &gone {
                w.delete_user(*id)?;
            }
            w.commit()?;
            report.removed = gone.len() as u32;
        }
        self.emit(Change::AccountsChanged);
        Ok(report)
    }
}

/// An address or CIDR range: (network, prefix length).
pub fn parse_net(s: &str) -> Option<(std::net::IpAddr, u8)> {
    let s = s.trim();
    let (addr, len) = match s.split_once('/') {
        Some((a, l)) => (a, Some(l.parse::<u8>().ok()?)),
        None => (s, None),
    };
    let ip: std::net::IpAddr = addr.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    let len = len.unwrap_or(max);
    (len <= max).then_some((ip, len))
}

/// Whether `ip` is inside any of the ranges.
pub fn ip_trusted(ip: std::net::IpAddr, ranges: &[String]) -> bool {
    use std::net::IpAddr;
    // An IPv4 peer reached over a dual-stack socket arrives as ::ffff:a.b.c.d.
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    };
    ranges.iter().filter_map(|r| parse_net(r)).any(|(net, len)| match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            let mask = if len == 0 { 0 } else { u32::MAX << (32 - len) };
            u32::from(a) & mask == u32::from(n) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            let mask = if len == 0 { 0 } else { u128::MAX << (128 - len) };
            u128::from(a) & mask == u128::from(n) & mask
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_api_types::{SyncSource, SyncUser};

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    #[test]
    fn groups_map_to_roles() {
        let map = RoleMap { admins: vec!["hyrust-admins".into()], moderators: vec!["mods".into()], users: vec!["family".into()], require_group: true };
        let g = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(role_from_groups(&map, &g(&["mods", "HYRUST-ADMINS"])), Some(Role::Admin));
        assert_eq!(role_from_groups(&map, &g(&["mods"])), Some(Role::Moderator));
        assert_eq!(role_from_groups(&map, &g(&["family"])), Some(Role::User));
        assert_eq!(role_from_groups(&map, &g(&["strangers"])), None, "a group is required");
        let open = RoleMap { require_group: false, ..map };
        assert_eq!(role_from_groups(&open, &[]), Some(Role::User));
    }

    #[test]
    fn trusted_ranges() {
        let r = vec!["192.0.2.0/24".to_string(), "fd7a:115c:a1e0::/48".to_string(), "127.0.0.1".to_string()];
        assert!(ip_trusted("192.0.2.200".parse().unwrap(), &r));
        assert!(!ip_trusted("192.0.3.1".parse().unwrap(), &r));
        assert!(ip_trusted("::ffff:127.0.0.1".parse().unwrap(), &r), "v4-mapped");
        assert!(ip_trusted("fd7a:115c:a1e0::1".parse().unwrap(), &r));
        assert!(!ip_trusted("198.51.100.2".parse().unwrap(), &r));
        assert!(parse_net("192.0.2.0/33").is_none() && parse_net("nope").is_none());
    }

    #[test]
    fn outside_accounts_never_take_a_local_name_or_owner() {
        let (_d, lib) = lib();
        lib.create_user(&Actor::local(), "boss", "password1", Role::Owner).unwrap();
        let (_, a) = lib.external_user(UserSource::Proxy { name: "boss".into() }, "boss", Role::Owner, None).unwrap();
        assert_eq!((a.name.as_str(), a.role), ("boss-2", Role::Admin), "suffixed, and admin at most");
        // the same proxy user again is the same account, with the new role
        let (id1, _) = lib.external_user(UserSource::Proxy { name: "boss".into() }, "boss", Role::User, None).unwrap();
        let (id2, b) = lib.external_user(UserSource::Proxy { name: "boss".into() }, "boss", Role::Moderator, None).unwrap();
        assert_eq!((id1, b.role), (id2, Role::Moderator));
        // OpenID Connect accounts are matched by issuer and subject, not name
        let oidc = |sub: &str| UserSource::Oidc { issuer: "https://id.example".into(), subject: sub.into() };
        let (x, _) = lib.external_user(oidc("abc"), "ann@example.com", Role::User, None).unwrap();
        let (y, r) = lib.external_user(oidc("abc"), "ann.renamed@example.com", Role::User, None).unwrap();
        assert_eq!((x, r.name.as_str()), (y, "ann"));
        // and their role cannot be changed here
        assert!(lib.set_user_role(&Actor::local(), x, Role::Moderator).is_err());
    }

    #[test]
    fn sync_needs_the_registered_key_and_caps_roles() {
        let (_d, lib) = lib();
        let mut s = IdentitySettings::default();
        s.sync.push(SyncSource { name: "ldap".into(), key_prefix: "abcdef12".into(), max_role: Role::Moderator });
        assert!(lib.set_identity_settings(&Actor { role: Role::Admin, name: "a".into(), user_id: None }, s.clone()).is_err(), "owner only");
        lib.set_identity_settings(&Actor::local(), s).unwrap();
        let req = SyncRequest {
            source: "ldap".into(),
            users: vec![
                SyncUser { name: "amy".into(), role: Role::Admin, disabled: false, permissions: None },
                SyncUser { name: "bob".into(), role: Role::User, disabled: true, permissions: Some(vec![Permission::SearchForAndFetchFiles, Permission::ManageDatabase]) },
            ],
            prune: true,
        };
        assert!(lib.sync_users(Some("00000000"), &req).is_err(), "wrong key");
        assert!(lib.sync_users(None, &req).is_err(), "no key");
        let r = lib.sync_users(Some("ABCDEF12"), &req).unwrap();
        assert_eq!((r.created, r.updated, r.removed), (2, 0, 0));
        let users = lib.users().unwrap();
        let amy = users.iter().find(|u| u.name == "amy").unwrap();
        let bob = users.iter().find(|u| u.name == "bob").unwrap();
        assert_eq!(amy.role, Role::Moderator, "capped at the source's maximum");
        assert_eq!(bob.status, UserStatus::Disabled);
        let raw = lib.store.read().unwrap().user(bob.id).unwrap().unwrap();
        assert_eq!(raw.permissions, Some(vec![Permission::SearchForAndFetchFiles]), "permissions capped too");
        // pruning removes whoever the source no longer lists
        let r = lib.sync_users(Some("abcdef12"), &SyncRequest { source: "ldap".into(), users: req.users[..1].to_vec(), prune: true }).unwrap();
        assert_eq!((r.created, r.updated, r.removed), (0, 1, 1));
        assert!(lib.users().unwrap().iter().all(|u| u.name != "bob"));
    }
}
