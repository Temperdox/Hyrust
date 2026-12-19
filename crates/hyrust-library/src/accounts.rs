//! Accounts: people who sign in with a name and password (or through
//! another service), each with a role. Guests are not accounts: anyone not
//! signed in is a guest, and may browse the booru when the owner allows it.
//!
//! Who may change what:
//! * a moderator approves or turns down sign-ups;
//! * an admin makes users moderators and back, disables or removes users
//!   and moderators, and hands out invite codes;
//! * the owner (one per library) does all that to admins too, makes users
//!   or moderators admins, and passes ownership on.
//!
//! Sign-up follows the owner's settings: open (anyone becomes a user at
//! once), approval (the account is made at once but unverified: it can
//! sign in and has a profile, sees only what a guest may, and becomes a
//! user when a moderator approves it), invite codes (a valid code skips
//! approval). Approval and invites can both be on, so a
//! code gets you in at once and without one you wait.
//!
//! Sessions are random tokens (`hys_` + 64 hex); only their SHA-256 is
//! stored. Passwords are Argon2id PHC strings.

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use hyrust_api_types::{AccountSettings, Change, InviteInfo, NewInvite, SessionInfo, SignupOutcome, UserInfo};
use hyrust_core::{InviteRecord, Permission, Role, SessionRecord, UserRecord, UserSource, UserStatus, now_ms};
use sha2::{Digest, Sha256};

use crate::{Library, LibraryError, Result};

const SETTINGS_KEY: &str = "accounts";
pub const TOKEN_PREFIX: &str = "hys_";
/// How many sign-ups may wait for approval at once.
pub const MAX_WAITING_SIGNUPS: usize = 200;
const DAY_MS: u64 = 86_400_000;
/// How stale a session's last-seen time may get before a request updates
/// it, so browsing does not write to the database on every request.
const SEEN_SLACK_MS: u64 = 10 * 60 * 1000;

/// What an account's role lets it do through the API. Keys keep their own
/// permission lists; this is for people signed in.
pub fn role_permissions(role: Role) -> Vec<Permission> {
    use Permission::*;
    match role {
        // (a bot's are its key's; this is what one has with none set)
        Role::Guest | Role::Unverified | Role::User | Role::Bot => vec![SearchForAndFetchFiles],
        Role::Moderator => vec![
            SearchForAndFetchFiles,
            EditFileTags,
            EditFileNotes,
            EditFileRatings,
            EditFileRelationships,
            EditFileTimes,
        ],
        Role::Admin | Role::Owner => Permission::ALL.to_vec(),
    }
}

/// Who someone is, for deciding what they may do to accounts.
#[derive(Clone, Debug)]
pub struct Actor {
    pub role: Role,
    pub name: String,
    /// The acting account, when it is one (keys and the local CLI are not).
    pub user_id: Option<u32>,
}

impl Actor {
    /// The command line on the library's own machine: acts as the owner.
    pub fn local() -> Self {
        Self { role: Role::Owner, name: "local".into(), user_id: None }
    }
}

fn forbidden(msg: impl Into<String>) -> LibraryError {
    LibraryError::Forbidden(msg.into())
}

fn invalid(msg: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(msg.into())
}

pub fn valid_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.len() < 3 || n.len() > 32 {
        return Err(invalid("a name is 3 to 32 characters"));
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        return Err(invalid("a name is letters, digits, '_', '-' and '.'"));
    }
    Ok(n.to_string())
}

fn valid_password(p: &str) -> Result<()> {
    if p.chars().count() < 8 {
        return Err(invalid("a password is at least 8 characters"));
    }
    if p.len() > 1024 {
        return Err(invalid("that password is too long"));
    }
    Ok(())
}

pub fn hash_password(password: &str) -> Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| LibraryError::Invalid(format!("could not hash the password: {e}")))
}

fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// A hash to check against when the name is unknown, so a wrong name takes
/// as long as a wrong password and names cannot be probed by timing.
fn dummy_hash() -> &'static str {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| hash_password("not a real password, only for timing").unwrap_or_default())
}

/// What a session is called in its account's list: the start of the hash
/// it is kept under, which names it without being able to sign in.
fn session_id(hash: &[u8; 32]) -> String {
    hash[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.trim().as_bytes()).into()
}

fn new_token() -> String {
    let bytes: [u8; 32] = rand::random();
    let mut s = String::with_capacity(TOKEN_PREFIX.len() + 64);
    s.push_str(TOKEN_PREFIX);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Ten characters from an alphabet without look-alikes (no 0/O, 1/I/L).
fn new_invite_code() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
    (0..10).map(|_| ALPHABET[rand::random_range(0..ALPHABET.len())] as char).collect()
}

/// A recovery code: twenty characters of the invite alphabet (about 99
/// bits), in groups of five. Long and random, so its plain SHA-256 is kept.
fn new_recovery_code() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
    let mut s = String::with_capacity(23);
    for i in 0..20 {
        if i > 0 && i % 5 == 0 {
            s.push('-');
        }
        s.push(ALPHABET[rand::random_range(0..ALPHABET.len())] as char);
    }
    s
}

/// A typed recovery code as it is hashed: its letters and digits, upper case.
fn recovery_hash(code: &str) -> [u8; 32] {
    let plain: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    Sha256::digest(plain.as_bytes()).into()
}

pub(crate) fn user_info(id: u32, u: &UserRecord) -> UserInfo {
    UserInfo {
        id,
        name: u.name.clone(),
        role: u.role,
        status: u.status,
        source: u.source.clone(),
        created_ms: u.created_ms,
        last_login_ms: u.last_login_ms,
        invite: u.invite.clone(),
        has_password: u.password_hash.is_some(),
        custom_role: None,
        custom_roles: Vec::new(),
    }
}

/// An account's summary with the roles it holds, highest first.
fn with_roles(info: UserInfo, held: Option<&Vec<u32>>) -> UserInfo {
    let held = held.cloned().unwrap_or_default();
    UserInfo { custom_role: held.first().copied(), custom_roles: held, ..info }
}

fn invite_info(code: &str, i: &InviteRecord, now: u64) -> InviteInfo {
    InviteInfo {
        code: code.to_string(),
        created_by: i.created_by.clone(),
        created_ms: i.created_ms,
        expires_ms: i.expires_ms,
        max_uses: i.max_uses,
        uses: i.uses,
        note: i.note.clone(),
        usable: invite_usable(i, now),
        used_by: Vec::new(),
    }
}

/// Is this account waiting for a moderator's approval?
pub fn waiting(u: &UserRecord) -> bool {
    u.status == UserStatus::Pending || (u.role == Role::Unverified && u.status == UserStatus::Active)
}

fn invite_usable(i: &InviteRecord, now: u64) -> bool {
    i.expires_ms.is_none_or(|e| e > now) && i.max_uses.is_none_or(|m| i.uses < m)
}

/// A signed-in session: the account behind a token.
#[derive(Clone, Debug)]
pub struct SessionUser {
    pub id: u32,
    pub name: String,
    pub role: Role,
    pub permissions: Vec<Permission>,
    /// What its role of the library's own making says it sees and which
    /// pages it may open, if it has one that says (`roles`).
    pub sees: Option<hyrust_api_types::Sees>,
    pub pages: Option<Vec<String>>,
}

/// What an account may do: what another service set, or its role's.
/// (`Library::session_for` also counts a role of the library's own making.)
pub fn effective_permissions(u: &UserRecord) -> Vec<Permission> {
    u.permissions.clone().unwrap_or_else(|| role_permissions(u.role))
}

impl Library {
    pub fn account_settings(&self) -> Result<AccountSettings> {
        match self.store.read()?.setting(SETTINGS_KEY)? {
            Some(json) => serde_json::from_str(&json).map_err(|e| invalid(format!("account settings are unreadable: {e}"))),
            None => Ok(AccountSettings::default()),
        }
    }

    /// Admins and the owner change the sign-up and guest settings.
    pub fn set_account_settings(&self, actor: &Actor, mut s: AccountSettings) -> Result<AccountSettings> {
        if !actor.role.at_least(Role::Admin) {
            return Err(forbidden("only admins and the owner change account settings"));
        }
        s.session_days = s.session_days.clamp(1, 3650);
        // Deciding requests is never for guests or the unverified.
        if !s.request_role.at_least(Role::User) {
            s.request_role = Role::User;
        }
        s.request_users.sort_unstable();
        s.request_users.dedup();
        if !s.report_role.at_least(Role::User) {
            s.report_role = Role::User;
        }
        s.report_users.sort_unstable();
        s.report_users.dedup();
        let json = serde_json::to_string(&s).map_err(|e| invalid(e.to_string()))?;
        let mut w = self.store.write()?;
        w.put_setting(SETTINGS_KEY, &json)?;
        crate::reports::log(&mut w, actor, "accounts", "changed the account settings".into(), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(s)
    }

    pub fn users(&self) -> Result<Vec<UserInfo>> {
        let custom = self.custom_role_ids()?;
        let mut v: Vec<UserInfo> = self.store.read()?.users()?.iter().map(|(id, u)| with_roles(user_info(*id, u), custom.get(id))).collect();
        v.sort_by(|a, b| b.role.rank().cmp(&a.role.rank()).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(v)
    }

    pub fn user_info(&self, id: u32) -> Result<Option<UserInfo>> {
        let custom = self.custom_role_ids()?.remove(&id);
        Ok(self.store.read()?.user(id)?.map(|u| with_roles(user_info(id, &u), custom.as_ref())))
    }

    pub fn owner(&self) -> Result<Option<UserInfo>> {
        Ok(self.users()?.into_iter().find(|u| u.role == Role::Owner))
    }

    /// Create an account directly (the owner's CLI, or an admin adding
    /// someone). Admins may add users and moderators; the owner anyone but
    /// a second owner.
    pub fn create_user(&self, actor: &Actor, name: &str, password: &str, role: Role) -> Result<UserInfo> {
        let name = valid_name(name)?;
        valid_password(password)?;
        match role {
            Role::Guest => return Err(invalid("guests are not accounts")),
            Role::Owner => {
                if self.owner()?.is_some() {
                    return Err(invalid("this library already has an owner; pass ownership on instead"));
                }
                if actor.role != Role::Owner {
                    return Err(forbidden("only the owner (or the local command line) makes an owner"));
                }
            }
            Role::Admin if actor.role != Role::Owner => return Err(forbidden("only the owner makes admins")),
            _ if !actor.role.at_least(Role::Admin) => return Err(forbidden("only admins and the owner add accounts")),
            _ => {}
        }
        let hash = hash_password(password)?;
        let rec = UserRecord {
            name,
            password_hash: Some(hash),
            role,
            status: UserStatus::Active,
            source: UserSource::Local,
            created_ms: now_ms(),
            last_login_ms: None,
            invite: None,
            permissions: None,
            recovery_hash: None,
        };
        let id = self.insert_user(rec.clone())?;
        Ok(user_info(id, &rec))
    }

    fn insert_user(&self, rec: UserRecord) -> Result<u32> {
        let mut w = self.store.write()?;
        if rec.role == Role::Owner && w.users()?.into_iter().any(|(_, u)| u.role == Role::Owner) {
            return Err(invalid("this library already has an owner"));
        }
        if w.user_id_by_name(&rec.name)?.is_some() {
            return Err(invalid(format!("the name {:?} is taken", rec.name)));
        }
        let id = w.allocate_user_id()?;
        w.put_user(id, &rec)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(id)
    }

    /// An account with no password, for an invite key (`key_accounts`):
    /// its person comes in with the key, and may set a password later.
    pub(crate) fn create_user_without_password(&self, name: &str, role: Role) -> Result<UserInfo> {
        let name = valid_name(name)?;
        let rec = UserRecord {
            name,
            password_hash: None,
            role,
            status: UserStatus::Active,
            source: UserSource::Local,
            created_ms: now_ms(),
            last_login_ms: None,
            invite: None,
            permissions: None,
            recovery_hash: None,
        };
        let id = self.insert_user(rec.clone())?;
        Ok(user_info(id, &rec))
    }

    /// The first owner, claimed by someone who already holds an admin key
    /// (or the local CLI) on a library that has none.
    pub fn claim_owner(&self, actor: &Actor, name: &str, password: &str) -> Result<UserInfo> {
        if !actor.role.at_least(Role::Admin) {
            return Err(forbidden("claiming ownership needs an admin key"));
        }
        if self.owner()?.is_some() {
            return Err(invalid("this library already has an owner"));
        }
        self.create_user(&Actor { role: Role::Owner, ..actor.clone() }, name, password, Role::Owner)
    }

    /// Sign up from the booru (or the API). What happens depends on the
    /// settings; see the module notes.
    pub fn sign_up(&self, name: &str, password: &str, invite: Option<&str>) -> Result<SignupOutcome> {
        let settings = self.account_settings()?;
        let name = valid_name(name)?;
        valid_password(password)?;
        let code = invite.map(|c| c.trim().to_ascii_uppercase()).filter(|c| !c.is_empty());
        let now = now_ms();
        // Waiting for approval: the account exists and can sign in, unverified.
        let role = match &code {
            Some(c) => {
                if !settings.signup_invites {
                    return Err(invalid("invite codes are turned off here"));
                }
                let r = self.store.read()?;
                match r.invite(c)? {
                    Some(i) if invite_usable(&i, now) => Role::User,
                    Some(_) => return Err(invalid("that invite code has expired or is used up")),
                    None => return Err(invalid("that invite code is not valid")),
                }
            }
            None if settings.signup_open => Role::User,
            None if settings.signup_approval => Role::Unverified,
            None if settings.signup_invites => return Err(invalid("signing up here needs an invite code")),
            None => return Err(invalid("sign-up is closed")),
        };
        // Unapproved accounts cannot pile up without end.
        if role == Role::Unverified && self.store.read()?.users()?.iter().filter(|(_, u)| waiting(u)).count() >= MAX_WAITING_SIGNUPS {
            return Err(invalid("too many sign-ups are waiting for approval already; try again later"));
        }
        let rec = UserRecord {
            name,
            password_hash: Some(hash_password(password)?),
            role,
            status: UserStatus::Active,
            source: UserSource::Local,
            created_ms: now,
            last_login_ms: None,
            invite: code.clone(),
            permissions: None,
            recovery_hash: None,
        };
        let mut w = self.store.write()?;
        if w.user_id_by_name(&rec.name)?.is_some() {
            return Err(invalid(format!("the name {:?} is taken", rec.name)));
        }
        let mut used: Option<(String, String)> = None;
        if let Some(c) = &code {
            // Count the use in the same transaction, re-checked, so two
            // sign-ups cannot both take an invite's last use.
            let mut i = w.invite(c)?.ok_or_else(|| invalid("that invite code is not valid"))?;
            if !invite_usable(&i, now) {
                return Err(invalid("that invite code has expired or is used up"));
            }
            i.uses += 1;
            w.put_invite(c, &i)?;
            used = Some((c.clone(), i.created_by.clone()));
        }
        let id = w.allocate_user_id()?;
        w.put_user(id, &rec)?;
        if let Some((c, by)) = &used {
            // who came in on whose invite, for the record
            let who = Actor {
                role,
                name: rec.name.clone(),
                user_id: Some(id),
            };
            crate::reports::log(
                &mut w,
                &who,
                "accounts",
                format!("signed up with the invite code {c} ({by} made it)"),
                None,
            )?;
        }
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(SignupOutcome { user: user_info(id, &rec), pending: role == Role::Unverified })
    }

    /// Check a name and password. Returns a new session token and who it is.
    pub fn log_in(&self, name: &str, password: &str) -> Result<(String, UserInfo)> {
        let r = self.store.read()?;
        let found = match r.user_id_by_name(name)? {
            Some(id) => r.user(id)?.map(|u| (id, u)),
            None => None,
        };
        drop(r);
        let ok = match &found {
            Some((_, u)) => u.password_hash.as_deref().is_some_and(|h| verify_password(h, password)),
            None => {
                verify_password(dummy_hash(), password);
                false
            }
        };
        let Some((id, mut u)) = found.filter(|_| ok) else {
            return Err(LibraryError::Unauthorized("wrong name or password".into()));
        };
        match u.status {
            UserStatus::Pending => return Err(forbidden("this account is waiting for approval")),
            UserStatus::Disabled => return Err(forbidden("this account is disabled")),
            UserStatus::Active => {}
        }
        let now = now_ms();
        u.last_login_ms = Some(now);
        let token = self.start_session(id, &u, now)?;
        Ok((token, user_info(id, &u)))
    }

    /// Open a session for an account (password sign-in, or another service
    /// vouching for it). Updates `last_login_ms` on the live user record.
    pub fn start_session(&self, id: u32, _u: &UserRecord, now: u64) -> Result<String> {
        let days = self.account_settings()?.session_days as u64;
        let token = new_token();
        let rec = SessionRecord { user_id: id, created_ms: now, expires_ms: now + days * DAY_MS, last_seen_ms: now, device: String::new(), address: None };
        let mut w = self.store.write()?;
        let mut cur = w.user(id)?.ok_or_else(|| invalid("no such account"))?;
        if cur.status != UserStatus::Active {
            return Err(forbidden("this account is disabled"));
        }
        cur.last_login_ms = Some(now);
        w.delete_expired_sessions(now)?;
        w.put_session(&token_hash(&token), &rec)?;
        w.put_user(id, &cur)?;
        w.commit()?;
        Ok(token)
    }

    /// The account a session token belongs to, if the session is live and
    /// the account active.
    pub fn session_user(&self, token: &str) -> Result<Option<SessionUser>> {
        let h = token_hash(token);
        let now = now_ms();
        let r = self.store.read()?;
        let Some(s) = r.session(&h)? else { return Ok(None) };
        if s.expires_ms <= now {
            return Ok(None);
        }
        let Some(u) = r.user(s.user_id)? else { return Ok(None) };
        drop(r);
        if u.status != UserStatus::Active {
            return Ok(None);
        }
        if now.saturating_sub(s.last_seen_ms) > SEEN_SLACK_MS {
            // A session in use is renewed: it runs `session_days` from when
            // it was last used, not from the sign-in, so somebody who keeps
            // using a device is not asked for the password again. One left
            // unused that long ends, and any can be ended from the
            // account's list of devices. (Read again inside the write: the
            // account may have been disabled meanwhile.)
            let days = self.account_settings()?.session_days as u64;
            let mut w = self.store.write()?;
            if let Some(cur_s) = w.session(&h)?
                && w.user(cur_s.user_id)?.is_some_and(|cur_u| cur_u.status == UserStatus::Active)
            {
                w.put_session(&h, &SessionRecord { last_seen_ms: now, expires_ms: cur_s.expires_ms.max(now + days * DAY_MS), ..cur_s })?;
                w.commit()?;
            } else {
                return Ok(None);
            }
        }
        // Unverified: what a guest may, so nothing where guests may not browse.
        let mut session = self.session_for(s.user_id, &u)?;
        if u.role == Role::Unverified && !self.account_settings()?.guest_browse {
            session.permissions = Vec::new();
        }
        Ok(Some(session))
    }

    /// Note what a new session was signed in from: the device as it named
    /// itself, and its address.
    pub fn name_session(&self, token: &str, device: &str, address: Option<String>) -> Result<()> {
        let h = token_hash(token);
        let mut w = self.store.write()?;
        if let Some(s) = w.session(&h)? {
            // a name is for people to read: one line, not too long
            let device: String = device.chars().filter(|c| !c.is_control()).take(160).collect();
            w.put_session(&h, &SessionRecord { device: device.trim().to_string(), address, ..s })?;
            w.commit()?;
        }
        Ok(())
    }

    /// Where an account is signed in: its live sessions, the most
    /// recently used first. `current` is the token asking, to mark its own.
    pub fn sessions_of(&self, user_id: u32, current: Option<&str>) -> Result<Vec<SessionInfo>> {
        let now = now_ms();
        let mine = current.map(token_hash);
        let mut out: Vec<SessionInfo> = self
            .store
            .read()?
            .sessions_keyed()?
            .into_iter()
            .filter(|(_, s)| s.user_id == user_id && s.expires_ms > now)
            .map(|(h, s)| SessionInfo { id: session_id(&h), device: s.device, address: s.address, created_ms: s.created_ms, last_seen_ms: s.last_seen_ms, expires_ms: s.expires_ms, current: mine == Some(h) })
            .collect();
        out.sort_by_key(|s| std::cmp::Reverse(s.last_seen_ms));
        Ok(out)
    }

    /// End one of an account's own sessions, by the id its list gives.
    /// False when it has no such session.
    pub fn end_session(&self, user_id: u32, id: &str) -> Result<bool> {
        let found = self.store.read()?.sessions_keyed()?.into_iter().find(|(h, s)| s.user_id == user_id && session_id(h) == id);
        let Some((h, _)) = found else { return Ok(false) };
        let mut w = self.store.write()?;
        let gone = w.delete_session(&h)?;
        w.commit()?;
        Ok(gone)
    }

    /// End every session of an account but the one asking. Gives how many
    /// ended.
    pub fn end_other_sessions(&self, user_id: u32, keep_token: &str) -> Result<usize> {
        let keep = token_hash(keep_token);
        let others: Vec<[u8; 32]> = self.store.read()?.sessions_keyed()?.into_iter().filter(|(h, s)| s.user_id == user_id && *h != keep).map(|(h, _)| h).collect();
        let mut w = self.store.write()?;
        for h in &others {
            w.delete_session(h)?;
        }
        w.commit()?;
        Ok(others.len())
    }

    pub fn log_out(&self, token: &str) -> Result<()> {
        let mut w = self.store.write()?;
        w.delete_session(&token_hash(token))?;
        w.commit()?;
        Ok(())
    }

    /// Change one's own password; every other session ends.
    pub fn change_password(&self, user_id: u32, old: &str, new: &str, keep_token: Option<&str>) -> Result<()> {
        valid_password(new)?;
        let u = self.store.read()?.user(user_id)?.ok_or_else(|| invalid("no such account"))?;
        if !u.password_hash.as_deref().is_some_and(|h| verify_password(h, old)) {
            return Err(LibraryError::Unauthorized("the current password is wrong".into()));
        }
        let new_hash = hash_password(new)?;
        let keep = keep_token.map(token_hash);
        let mut w = self.store.write()?;
        let mut cur = w.user(user_id)?.ok_or_else(|| invalid("no such account"))?;
        cur.password_hash = Some(new_hash);
        let kept = match &keep {
            Some(h) => w.session(h)?,
            None => None,
        };
        w.put_user(user_id, &cur)?;
        w.delete_sessions_of(user_id)?;
        if let (Some(h), Some(s)) = (keep, kept) {
            w.put_session(&h, &s)?;
        }
        w.commit()?;
        Ok(())
    }

    /// Whether the account has a recovery code.
    pub fn has_recovery_code(&self, user_id: u32) -> Result<bool> {
        Ok(self.store.read()?.user(user_id)?.is_some_and(|u| u.recovery_hash.is_some()))
    }

    /// Make the account a recovery code, in place of any it had. The code
    /// is returned once and only its hash kept. It asks for the password,
    /// so a session someone else got hold of cannot take the account over.
    pub fn new_recovery_code(&self, user_id: u32, password: &str) -> Result<String> {
        let u = self.store.read()?.user(user_id)?.ok_or_else(|| invalid("no such account"))?;
        if !matches!(u.source, UserSource::Local) {
            return Err(invalid("this account signs in through another service"));
        }
        if !u.password_hash.as_deref().is_some_and(|h| verify_password(h, password)) {
            return Err(LibraryError::Unauthorized("the password is wrong".into()));
        }
        let code = new_recovery_code();
        let rec_hash = recovery_hash(&code);
        let mut w = self.store.write()?;
        let mut cur = w.user(user_id)?.ok_or_else(|| invalid("no such account"))?;
        cur.recovery_hash = Some(rec_hash);
        w.put_user(user_id, &cur)?;
        w.commit()?;
        Ok(code)
    }

    /// Set a new password with the account's name and recovery code. Every
    /// session of the account ends, and the code is used up: a new one is
    /// returned in its place.
    pub fn recover_account(&self, name: &str, code: &str, new_password: &str) -> Result<String> {
        valid_password(new_password)?;
        let r = self.store.read()?;
        let found = match r.user_id_by_name(name)? {
            Some(id) => r.user(id)?.map(|u| (id, u)),
            None => None,
        };
        drop(r);
        let given = recovery_hash(code);
        let Some((id, u)) = found.filter(|(_, u)| {
            matches!(u.source, UserSource::Local)
                && u.recovery_hash.is_some_and(|h| h.iter().zip(given.iter()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0)
        }) else {
            return Err(LibraryError::Unauthorized("wrong name or recovery code".into()));
        };
        if u.status == UserStatus::Disabled {
            return Err(forbidden("this account is disabled"));
        }
        let next = new_recovery_code();
        let next_pw_hash = hash_password(new_password)?;
        let next_rec_hash = recovery_hash(&next);
        let mut w = self.store.write()?;
        let mut cur = w.user(id)?.ok_or_else(|| LibraryError::Unauthorized("wrong name or recovery code".into()))?;
        if cur.status == UserStatus::Disabled {
            return Err(forbidden("this account is disabled"));
        }
        cur.password_hash = Some(next_pw_hash);
        cur.recovery_hash = Some(next_rec_hash);
        w.put_user(id, &cur)?;
        w.delete_sessions_of(id)?;
        w.commit()?;
        Ok(next)
    }

    /// Whether `actor` may act on an account that has `target` role.
    fn may_manage(actor: &Actor, target: Role) -> bool {
        match actor.role {
            Role::Owner => target != Role::Owner,
            Role::Admin => target.rank() < Role::Admin.rank(),
            _ => false,
        }
    }

    /// Change an account's role. Admins move people between user and
    /// moderator; the owner also makes and unmakes admins. Nobody becomes
    /// owner this way (see `transfer_ownership`).
    pub fn set_user_role(&self, actor: &Actor, id: u32, role: Role) -> Result<UserInfo> {
        let info = self.change_rank(actor, id, role)?;
        // a built-in role set by hand ends the roles of the library's own
        self.forget_custom_role(id)?;
        self.emit(Change::AccountsChanged);
        Ok(info)
    }

    /// An account's rank, with the checks of `set_user_role`, and nothing
    /// done to the roles of the library's own it holds.
    pub(crate) fn change_rank(&self, actor: &Actor, id: u32, role: Role) -> Result<UserInfo> {
        let mut u = self.store.read()?.user(id)?.ok_or_else(|| invalid(format!("no account {id}")))?;
        Self::may_rank(actor, &u, role)?;
        let was = u.role;
        u.role = role;
        let mut w = self.store.write()?;
        w.put_user(id, &u)?;
        if was != role {
            let undo = crate::reports::Undo { role: Some((id, was)), ..Default::default() };
            crate::reports::log(&mut w, actor, "accounts", format!("made {} a {} (was a {})", u.name, role.name(), was.name()), Some(undo))?;
        }
        w.commit()?;
        Ok(user_info(id, &u))
    }

    /// Whether a change of several things at once would go through, asked
    /// before the first is made, so a refused one leaves nothing done.
    pub fn may_change_user(&self, actor: &Actor, id: u32, password: Option<&str>, role: Option<Role>, disabled: Option<bool>) -> Result<()> {
        let mut u = self.store.read()?.user(id)?.ok_or_else(|| invalid(format!("no account {id}")))?;
        if let Some(p) = password {
            Self::may_reset(actor, id, &u, p)?;
        }
        if let Some(r) = role {
            Self::may_rank(actor, &u, r)?;
            u.role = r;
        }
        if let Some(d) = disabled {
            Self::may_disable(actor, &u, d)?;
        }
        Ok(())
    }

    fn may_rank(actor: &Actor, u: &UserRecord, role: Role) -> Result<()> {
        if matches!(role, Role::Guest | Role::Owner) {
            return Err(invalid("an account is unverified, a user, a moderator or an admin; ownership is passed on separately"));
        }
        if !Self::may_manage(actor, u.role) {
            return Err(forbidden(format!("a {} cannot change a {}'s role", actor.role.name(), u.role.name())));
        }
        if role == Role::Admin && actor.role != Role::Owner {
            return Err(forbidden("only the owner makes admins"));
        }
        if !matches!(u.source, UserSource::Local) {
            return Err(invalid("this account's role comes from another service; change it there"));
        }
        Ok(())
    }

    fn may_disable(actor: &Actor, u: &UserRecord, disabled: bool) -> Result<()> {
        if !Self::may_manage(actor, u.role) {
            return Err(forbidden(format!("a {} cannot {} a {}", actor.role.name(), if disabled { "disable" } else { "enable" }, u.role.name())));
        }
        if u.status == UserStatus::Pending {
            return Err(invalid("approve or turn down a pending account instead"));
        }
        Ok(())
    }

    fn may_reset(actor: &Actor, id: u32, u: &UserRecord, password: &str) -> Result<()> {
        valid_password(password)?;
        if actor.user_id != Some(id) && !Self::may_manage(actor, u.role) {
            return Err(forbidden(format!("a {} cannot reset a {}'s password", actor.role.name(), u.role.name())));
        }
        if !matches!(u.source, UserSource::Local) {
            return Err(invalid("this account signs in through another service"));
        }
        Ok(())
    }

    /// Approve a sign-up that is waiting (moderators and above): the
    /// unverified account becomes a user. (`Pending` is how such accounts
    /// were kept before there was an unverified role.)
    pub fn approve_user(&self, actor: &Actor, id: u32) -> Result<UserInfo> {
        if !actor.role.at_least(Role::Moderator) {
            return Err(forbidden("approving sign-ups needs a moderator or above"));
        }
        let mut u = self.store.read()?.user(id)?.ok_or_else(|| invalid(format!("no account {id}")))?;
        if !waiting(&u) {
            return Err(invalid("that account is not waiting for approval"));
        }
        if !matches!(u.source, UserSource::Local) {
            return Err(invalid("this account's role comes from another service; change it there"));
        }
        u.status = UserStatus::Active;
        u.role = Role::User;
        let mut w = self.store.write()?;
        w.put_user(id, &u)?;
        crate::reports::log(&mut w, actor, "accounts", format!("approved {}'s sign-up", u.name), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(user_info(id, &u))
    }

    /// Turn a pending sign-up down: the account is removed.
    pub fn reject_user(&self, actor: &Actor, id: u32) -> Result<()> {
        if !actor.role.at_least(Role::Moderator) {
            return Err(forbidden("turning sign-ups down needs a moderator or above"));
        }
        let u = self.store.read()?.user(id)?.ok_or_else(|| invalid(format!("no account {id}")))?;
        if !waiting(&u) {
            return Err(invalid("that account is not waiting for approval"));
        }
        let mut w = self.store.write()?;
        w.delete_user(id)?;
        crate::key_accounts::revoke_keys_for_user(&mut w, id)?;
        crate::social::forget_user(&mut w, id)?;
        crate::reports::log(&mut w, actor, "accounts", format!("turned down {}'s sign-up", u.name), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(())
    }

    /// Disable or re-enable an account. Disabling signs it out everywhere.
    pub fn set_user_disabled(&self, actor: &Actor, id: u32, disabled: bool) -> Result<UserInfo> {
        let mut u = self.store.read()?.user(id)?.ok_or_else(|| invalid(format!("no account {id}")))?;
        Self::may_disable(actor, &u, disabled)?;
        let was = u.status == UserStatus::Disabled;
        u.status = if disabled { UserStatus::Disabled } else { UserStatus::Active };
        let mut w = self.store.write()?;
        w.put_user(id, &u)?;
        if disabled {
            w.delete_sessions_of(id)?;
        }
        if was != disabled {
            let undo = crate::reports::Undo { disabled: Some((id, was)), ..Default::default() };
            crate::reports::log(&mut w, actor, "accounts", format!("{} {}'s account", if disabled { "disabled" } else { "enabled" }, u.name), Some(undo))?;
        }
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(user_info(id, &u))
    }

    pub fn delete_user(&self, actor: &Actor, id: u32) -> Result<()> {
        let u = self.store.read()?.user(id)?.ok_or_else(|| invalid(format!("no account {id}")))?;
        if !Self::may_manage(actor, u.role) {
            return Err(forbidden(format!("a {} cannot remove a {}", actor.role.name(), u.role.name())));
        }
        let mut w = self.store.write()?;
        w.delete_user(id)?;
        crate::key_accounts::revoke_keys_for_user(&mut w, id)?;
        crate::social::forget_user(&mut w, id)?;
        crate::reports::log(&mut w, actor, "accounts", format!("removed {}'s account", u.name), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(())
    }

    /// Set a new password for someone else (admins for users and
    /// moderators, the owner for admins too). Their sessions end.
    pub fn reset_password(&self, actor: &Actor, id: u32, password: &str) -> Result<()> {
        let mut u = self.store.read()?.user(id)?.ok_or_else(|| invalid(format!("no account {id}")))?;
        let own = actor.user_id == Some(id);
        Self::may_reset(actor, id, &u, password)?;
        u.password_hash = Some(hash_password(password)?);
        let mut w = self.store.write()?;
        w.put_user(id, &u)?;
        w.delete_sessions_of(id)?;
        if !own {
            crate::reports::log(&mut w, actor, "accounts", format!("reset {}'s password", u.name), None)?;
        }
        w.commit()?;
        Ok(())
    }

    /// Pass ownership to another active account; the old owner becomes an
    /// admin. Only the owner (or the local CLI) does this.
    pub fn transfer_ownership(&self, actor: &Actor, to: u32) -> Result<UserInfo> {
        if actor.role != Role::Owner {
            return Err(forbidden("only the owner passes ownership on"));
        }
        let mut w = self.store.write()?;
        let mut new = w.user(to)?.ok_or_else(|| invalid(format!("no account {to}")))?;
        if new.status != UserStatus::Active {
            return Err(invalid("ownership goes to an active account"));
        }
        if new.role == Role::Owner {
            return Ok(user_info(to, &new));
        }
        let old = w.users()?.into_iter().find(|(_, u)| u.role == Role::Owner);
        new.role = Role::Owner;
        if let Some((old_id, mut o)) = old {
            o.role = Role::Admin;
            w.put_user(old_id, &o)?;
        }
        w.put_user(to, &new)?;
        crate::reports::log(&mut w, actor, "accounts", format!("passed ownership to {}", new.name), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(user_info(to, &new))
    }

    // Invites

    pub fn invites(&self) -> Result<Vec<InviteInfo>> {
        let now = now_ms();
        let r = self.store.read()?;
        let users = r.users()?;
        let mut v: Vec<InviteInfo> = r
            .invites()?
            .iter()
            .map(|(c, i)| {
                let mut info = invite_info(c, i, now);
                info.used_by = users
                    .iter()
                    .filter(|(_, u)| u.invite.as_deref() == Some(c.as_str()))
                    .map(|(_, u)| u.name.clone())
                    .collect();
                info
            })
            .collect();
        v.sort_by_key(|i| std::cmp::Reverse(i.created_ms));
        Ok(v)
    }

    /// Admins and the owner hand out invite codes.
    pub fn create_invite(&self, actor: &Actor, req: &NewInvite) -> Result<InviteInfo> {
        if !actor.role.at_least(Role::Admin) {
            return Err(forbidden("only admins and the owner make invite codes"));
        }
        let now = now_ms();
        if req.max_uses == Some(0) {
            return Err(invalid("an invite needs at least one use"));
        }
        if req.expires_ms.is_some_and(|e| e <= now) {
            return Err(invalid("that expiry is already past"));
        }
        let rec = InviteRecord {
            created_by: actor.name.clone(),
            created_ms: now,
            expires_ms: req.expires_ms,
            max_uses: req.max_uses,
            uses: 0,
            note: req.note.trim().chars().take(200).collect(),
        };
        let mut w = self.store.write()?;
        let mut code = new_invite_code();
        while w.invite(&code)?.is_some() {
            code = new_invite_code();
        }
        w.put_invite(&code, &rec)?;
        crate::reports::log(&mut w, actor, "accounts", "made an invite code".into(), None)?;
        w.commit()?;
        self.emit(Change::AccountsChanged);
        Ok(invite_info(&code, &rec, now))
    }

    pub fn revoke_invite(&self, actor: &Actor, code: &str) -> Result<bool> {
        if !actor.role.at_least(Role::Admin) {
            return Err(forbidden("only admins and the owner revoke invite codes"));
        }
        let mut w = self.store.write()?;
        let gone = w.delete_invite(code.trim().to_ascii_uppercase().as_str())?;
        if gone {
            crate::reports::log(&mut w, actor, "accounts", "revoked an invite code".into(), None)?;
        }
        w.commit()?;
        if gone {
            self.emit(Change::AccountsChanged);
        }
        Ok(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_hash_and_verify() {
        let h = hash_password("password1").unwrap();
        let parsed = PasswordHash::new(&h);
        assert!(parsed.is_ok(), "{h} {parsed:?}");
        let v = Argon2::default().verify_password(b"password1", &parsed.unwrap());
        assert!(v.is_ok(), "{v:?}");
        assert!(verify_password(&h, "password1"));
        assert!(!verify_password(&h, "password2"));
    }
    use hyrust_api_types::NewInvite;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    fn actor(role: Role) -> Actor {
        Actor { role, name: role.name().into(), user_id: None }
    }

    #[test]
    fn owner_admin_moderator_elevation_rules() {
        let (_d, lib) = lib();
        let owner = lib.claim_owner(&actor(Role::Admin), "boss", "correct horse").unwrap();
        assert_eq!(owner.role, Role::Owner);
        assert!(lib.claim_owner(&actor(Role::Admin), "boss2", "correct horse").is_err(), "one owner");
        let o = actor(Role::Owner);
        let a = lib.create_user(&o, "anna", "password1", Role::Admin).unwrap();
        let u = lib.create_user(&o, "ulla", "password1", Role::User).unwrap();
        let admin = actor(Role::Admin);
        let moderator = actor(Role::Moderator);

        // an admin makes a user a moderator, but not an admin
        assert_eq!(lib.set_user_role(&admin, u.id, Role::Moderator).unwrap().role, Role::Moderator);
        assert!(matches!(lib.set_user_role(&admin, u.id, Role::Admin), Err(LibraryError::Forbidden(_))));
        // an admin cannot touch another admin or the owner
        assert!(matches!(lib.set_user_role(&admin, a.id, Role::User), Err(LibraryError::Forbidden(_))));
        assert!(matches!(lib.set_user_role(&admin, owner.id, Role::User), Err(LibraryError::Forbidden(_))));
        // a moderator changes no roles
        assert!(matches!(lib.set_user_role(&moderator, u.id, Role::User), Err(LibraryError::Forbidden(_))));
        // the owner makes admins and unmakes them
        assert_eq!(lib.set_user_role(&o, u.id, Role::Admin).unwrap().role, Role::Admin);
        assert_eq!(lib.set_user_role(&o, a.id, Role::Moderator).unwrap().role, Role::Moderator);
        // nobody becomes owner or guest by a role change
        assert!(lib.set_user_role(&o, u.id, Role::Owner).is_err());
        assert!(lib.set_user_role(&o, u.id, Role::Guest).is_err());
        // ownership passes on; the old owner becomes an admin
        assert_eq!(lib.transfer_ownership(&o, u.id).unwrap().role, Role::Owner);
        assert_eq!(lib.user_info(owner.id).unwrap().unwrap().role, Role::Admin);
        assert!(lib.transfer_ownership(&admin, owner.id).is_err());
    }

    #[test]
    fn an_account_sees_and_ends_its_own_sessions() {
        let (_d, lib) = lib();
        let o = actor(Role::Owner);
        let anna = lib.create_user(&o, "anna", "password1", Role::User).unwrap();
        let ulla = lib.create_user(&o, "ulla", "password1", Role::User).unwrap();
        let (here, _) = lib.log_in("anna", "password1").unwrap();
        let (there, _) = lib.log_in("anna", "password1").unwrap();
        let (hers, _) = lib.log_in("ulla", "password1").unwrap();
        lib.name_session(&here, "Hyrust app on
the study computer", Some("10.0.0.5".into())).unwrap();

        let list = lib.sessions_of(anna.id, Some(&here)).unwrap();
        assert_eq!(list.len(), 2, "her two, not ulla's");
        let mine = list.iter().find(|s| s.current).unwrap();
        assert_eq!(mine.device, "Hyrust app onthe study computer", "one line");
        assert_eq!(mine.address.as_deref(), Some("10.0.0.5"));
        let other = list.iter().find(|s| !s.current).unwrap();
        assert!(!here.contains(&mine.id) && !there.contains(&other.id), "an id is not the token");

        // nobody ends a session that is not their own
        assert!(!lib.end_session(ulla.id, &other.id).unwrap());
        assert!(lib.session_user(&there).unwrap().is_some());
        assert!(lib.end_session(anna.id, &other.id).unwrap());
        assert!(lib.session_user(&there).unwrap().is_none(), "that device is signed out");
        assert!(lib.session_user(&here).unwrap().is_some());

        // everywhere but here
        let (third, _) = lib.log_in("anna", "password1").unwrap();
        assert_eq!(lib.end_other_sessions(anna.id, &here).unwrap(), 1);
        assert!(lib.session_user(&third).unwrap().is_none());
        assert!(lib.session_user(&here).unwrap().is_some());
        assert!(lib.session_user(&hers).unwrap().is_some(), "ulla is untouched");
    }

    #[test]
    fn a_session_in_use_is_renewed() {
        let (_d, lib) = lib();
        lib.create_user(&actor(Role::Owner), "anna", "password1", Role::User).unwrap();
        let (token, _) = lib.log_in("anna", "password1").unwrap();
        let h = token_hash(&token);
        // as if signed in 29 days ago and not seen since yesterday
        let now = now_ms();
        let old = lib.store.read().unwrap().session(&h).unwrap().unwrap();
        let aged = SessionRecord { created_ms: now - 29 * DAY_MS, expires_ms: now + DAY_MS, last_seen_ms: now - DAY_MS, ..old };
        let mut w = lib.store.write().unwrap();
        w.put_session(&h, &aged).unwrap();
        w.commit().unwrap();

        assert!(lib.session_user(&token).unwrap().is_some());
        let after = lib.store.read().unwrap().session(&h).unwrap().unwrap();
        let days = lib.account_settings().unwrap().session_days as u64;
        assert!(after.expires_ms >= now + days * DAY_MS, "runs from this use, not from the sign-in");
        assert_eq!(after.created_ms, aged.created_ms);
    }

    #[test]
    fn sign_up_with_approval_and_invites() {
        let (_d, lib) = lib();
        let s = lib.account_settings().unwrap();
        assert!(s.guest_browse && s.signup_approval && s.signup_invites && !s.signup_open, "defaults");

        // no code: waits for approval as an unverified account, which can
        // sign in and may do what a guest may
        let out = lib.sign_up("newbie", "password1", None).unwrap();
        assert!(out.pending);
        assert_eq!(out.user.role, Role::Unverified);
        let (token, who) = lib.log_in("newbie", "password1").unwrap();
        assert!(token.starts_with(TOKEN_PREFIX));
        let session = lib.session_user(&token).unwrap().unwrap();
        assert_eq!((session.id, session.role, session.permissions.clone()), (who.id, Role::Unverified, role_permissions(Role::Guest)));
        // where guests may not browse, neither may the unverified
        let owner = Actor::local();
        lib.set_account_settings(&owner, AccountSettings { guest_browse: false, ..s.clone() }).unwrap();
        assert!(lib.session_user(&token).unwrap().unwrap().permissions.is_empty());
        lib.set_account_settings(&owner, s.clone()).unwrap();
        assert!(lib.approve_user(&actor(Role::User), out.user.id).is_err(), "users do not approve");
        assert_eq!(lib.approve_user(&actor(Role::Moderator), out.user.id).unwrap().role, Role::User);
        assert_eq!(lib.session_user(&token).unwrap().unwrap().role, Role::User, "the same session, now a user");
        assert!(lib.approve_user(&actor(Role::Moderator), out.user.id).is_err(), "not waiting any more");
        // an admin can send a user back to unverified, to be approved again
        lib.set_user_role(&actor(Role::Admin), out.user.id, Role::Unverified).unwrap();
        lib.approve_user(&actor(Role::Moderator), out.user.id).unwrap();
        // turning an unverified account down removes it
        let other = lib.sign_up("passerby", "password1", None).unwrap();
        lib.reject_user(&actor(Role::Moderator), other.user.id).unwrap();
        assert!(lib.log_in("passerby", "password1").is_err());

        // a code with two uses skips approval twice, then is used up
        let inv = lib
            .create_invite(&actor(Role::Admin), &NewInvite { max_uses: Some(2), expires_ms: None, note: "friends".into() })
            .unwrap();
        assert!(lib.create_invite(&actor(Role::Moderator), &NewInvite::default()).is_err(), "moderators do not invite");
        assert!(!lib.sign_up("friend1", "password1", Some(&inv.code.to_lowercase())).unwrap().pending);
        assert!(!lib.sign_up("friend2", "password1", Some(&inv.code)).unwrap().pending);
        assert!(lib.sign_up("friend3", "password1", Some(&inv.code)).is_err(), "used up");
        assert!(lib.sign_up("friend3", "password1", Some("NOPE")).is_err(), "unknown code");
        assert_eq!(lib.invites().unwrap()[0].uses, 2);
        assert!(!lib.invites().unwrap()[0].usable);
        // an expired code is refused
        let soon = lib
            .create_invite(&actor(Role::Owner), &NewInvite { max_uses: None, expires_ms: Some(now_ms() + 50), note: String::new() })
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert!(lib.sign_up("late", "password1", Some(&soon.code)).is_err());

        // names are unique regardless of case
        assert!(lib.sign_up("NEWBIE", "password1", None).is_err());
        // open sign-up makes users at once; everything off closes it
        let mut s = lib.account_settings().unwrap();
        s.signup_open = true;
        lib.set_account_settings(&actor(Role::Admin), s.clone()).unwrap();
        assert!(!lib.sign_up("walkin", "password1", None).unwrap().pending);
        s.signup_open = false;
        s.signup_approval = false;
        s.signup_invites = false;
        assert!(lib.set_account_settings(&actor(Role::Moderator), s.clone()).is_err());
        lib.set_account_settings(&actor(Role::Owner), s).unwrap();
        assert!(lib.sign_up("closed", "password1", None).is_err());
    }

    #[test]
    fn sessions_end_on_logout_disable_and_password_change() {
        let (_d, lib) = lib();
        let u = lib.create_user(&Actor::local(), "sam", "password1", Role::User).unwrap();
        assert!(matches!(lib.log_in("sam", "wrong pass"), Err(LibraryError::Unauthorized(_))));
        assert!(matches!(lib.log_in("nobody", "password1"), Err(LibraryError::Unauthorized(_))));
        let (t1, _) = lib.log_in("sam", "password1").unwrap();
        let (t2, _) = lib.log_in("SAM", "password1").unwrap();
        lib.log_out(&t1).unwrap();
        assert!(lib.session_user(&t1).unwrap().is_none());
        assert!(lib.session_user(&t2).unwrap().is_some());
        // a password change keeps the current session and ends the rest
        let (t3, _) = lib.log_in("sam", "password1").unwrap();
        lib.change_password(u.id, "password1", "password2", Some(&t3)).unwrap();
        assert!(lib.session_user(&t2).unwrap().is_none());
        assert!(lib.session_user(&t3).unwrap().is_some());
        assert!(lib.log_in("sam", "password1").is_err());
        // disabling signs out everywhere and blocks sign-in
        lib.set_user_disabled(&actor(Role::Admin), u.id, true).unwrap();
        assert!(lib.session_user(&t3).unwrap().is_none());
        assert!(matches!(lib.log_in("sam", "password2"), Err(LibraryError::Forbidden(_))));
        lib.set_user_disabled(&actor(Role::Admin), u.id, false).unwrap();
        assert!(lib.log_in("sam", "password2").is_ok());
        // the database holds no token (read once the library has let go of it)
        let db = Library::db_path(lib.root());
        drop(lib);
        let raw = std::fs::read(db).unwrap();
        assert!(!raw.windows(t3.len()).any(|w| w == t3.as_bytes()));
    }
}
