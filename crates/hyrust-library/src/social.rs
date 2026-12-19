//! What accounts keep for themselves, for the booru: a profile (a few
//! words, an avatar, a blacklist, followed searches), favourites, votes,
//! collections, and requests that the library subscribe to something.
//!
//! * **Favourites and votes** are sets of files per account (bitmaps). A
//!   file's score is kept beside them, (up, down) over all accounts, and
//!   changed in the same transaction as the vote.
//! * **Collections** are named, ordered lists of files. A public one can
//!   be seen by others; what they see of it is still only the files they
//!   may see.
//! * **Requests for a subscription** wait until someone who may decide
//!   accepts or denies them: the account settings name the least role
//!   that may, and any accounts that may as well.
//!
//! Nothing here checks what a caller may see: the API intersects with the
//! caller's visible files before showing anything.

use hyrust_api_types::{
    Change, CollectionBody, CollectionInfo, NewSubRequest, ProfilePatch, SubRequestDecision, SubRequestInfo, SubRequestStatus, UserProfile,
};
use hyrust_core::{Role, now_ms};
use hyrust_store::WriteTxn;
use hyrust_store::tables::{decode_bitmap, decode_json, encode_bitmap, encode_json};
use roaring::RoaringBitmap;
use serde::{Deserialize, Serialize};

use crate::accounts::Actor;
use crate::{Library, LibraryError, Result};

const PROFILE: &str = "profile";
const AVATAR: &str = "avatar";
const FAVOURITES: &str = "fav";
const UP: &str = "up";
const DOWN: &str = "down";
const NAME: &str = "name";
/// Where a Hyrust that takes no sign-in keeps what its one person keeps on
/// the booru (a picture, a name, favourites, votes, collections): under an
/// id no account ever gets, since accounts count from 1.
pub const LOCAL_USER: u32 = 0;
const LOCAL_NAME: &str = "local";
/// The posts an account has opened: once or more, twice or more, three
/// times or more. Three sets say "how often" well enough to order by, and
/// stay small where a count per post would not.
const SEEN: [&str; 3] = ["seen1", "seen2", "seen3"];
/// Views taken in one call.
pub const MAX_VIEWS: usize = 200;

pub const MAX_BIO: usize = 500;
pub const MAX_LINES: usize = 200;
pub const MAX_LINE: usize = 300;
pub const MAX_AVATAR: usize = 512 * 1024;
pub const MAX_COLLECTIONS: usize = 200;
pub const MAX_COLLECTION_FILES: usize = 20_000;
/// How many requests one account may have waiting at a time.
pub const MAX_WAITING_REQUESTS: usize = 5;

fn invalid(msg: impl Into<String>) -> LibraryError {
    LibraryError::Invalid(msg.into())
}

/// Someone else's collection is not changed; a private one is answered as
/// if it were not there, so its being there is not told.
fn not_anothers(c: &CollectionRecord, user: u32, id: u64) -> Result<()> {
    match c.owner == user {
        true => Ok(()),
        false if c.public => Err(forbidden("that collection is someone else's")),
        false => Err(LibraryError::NoSuchCollection(id)),
    }
}

fn forbidden(msg: impl Into<String>) -> LibraryError {
    LibraryError::Forbidden(msg.into())
}

/// A picture's type by its first bytes: only what a browser shows safely.
fn avatar_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

/// Lines of search, tidied: trimmed, empty ones and repeats dropped.
fn lines(input: Vec<String>, what: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for l in input {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if l.is_empty() || out.contains(&l) {
            continue;
        }
        if l.chars().count() > MAX_LINE {
            return Err(invalid(format!("a line of the {what} is over {MAX_LINE} characters")));
        }
        out.push(l);
    }
    if out.len() > MAX_LINES {
        return Err(invalid(format!("the {what} holds {MAX_LINES} lines at most")));
    }
    Ok(out)
}

fn text(s: &str, max: usize, what: &str) -> Result<String> {
    let s = s.trim();
    if s.chars().count() > max {
        return Err(invalid(format!("{what} is {max} characters at most")));
    }
    if s.chars().any(|c| c.is_control() && c != '\n') {
        return Err(invalid(format!("{what} holds characters that cannot be shown")));
    }
    Ok(s.to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CollectionRecord {
    owner: u32,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    public: bool,
    created_ms: u64,
    updated_ms: u64,
    #[serde(default)]
    files: Vec<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RequestRecord {
    user: u32,
    site: String,
    query: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    status: SubRequestStatus,
    created_ms: u64,
    #[serde(default)]
    decided_ms: Option<u64>,
    #[serde(default)]
    decided_by: Option<String>,
    #[serde(default)]
    reply: String,
    #[serde(default)]
    subscription: Option<u64>,
}

/// SplitMix64's finisher: a well-mixed number from any number.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn bitmap(bytes: Option<Vec<u8>>) -> Result<RoaringBitmap> {
    Ok(match bytes {
        Some(b) => decode_bitmap(&b)?,
        None => RoaringBitmap::new(),
    })
}

fn put_bitmap(w: &mut WriteTxn, user: u32, kind: &str, bm: &RoaringBitmap) -> Result<()> {
    if bm.is_empty() {
        w.put_user_data(user, kind, None)?;
    } else {
        w.put_user_data(user, kind, Some(&encode_bitmap(bm)?))?;
    }
    Ok(())
}

/// Everything an account kept goes with it: its votes leave the scores,
/// and its collections and requests are removed.
pub(crate) fn forget_user(w: &mut WriteTxn, user: u32) -> Result<()> {
    for (kind, bytes) in w.take_user_data(user)? {
        let up = kind == UP;
        if up || kind == DOWN {
            for file in decode_bitmap(&bytes)? {
                let (u, d) = w.post_score(file)?;
                w.put_post_score(file, if up { (u.saturating_sub(1), d) } else { (u, d.saturating_sub(1)) })?;
            }
        }
    }
    for (id, bytes) in w.collections()? {
        if decode_json::<CollectionRecord>(&bytes)?.owner == user {
            w.put_collection(id, None)?;
        }
    }
    for (id, bytes) in w.sub_requests()? {
        if decode_json::<RequestRecord>(&bytes)?.user == user {
            w.put_sub_request(id, None)?;
        }
    }
    Ok(())
}

/// A user's votes: the files voted up and those voted down.
pub struct Votes {
    pub up: RoaringBitmap,
    pub down: RoaringBitmap,
}

impl Library {
    fn user_name(&self, id: u32) -> Result<String> {
        if id == LOCAL_USER {
            return self.local_name();
        }
        Ok(self.store.read()?.user(id)?.map(|u| u.name).unwrap_or_else(|| format!("account {id}")))
    }

    // The person at a Hyrust without sign-in

    /// The name they gave themselves on the booru; "local" until they do.
    pub fn local_name(&self) -> Result<String> {
        let kept = self.store.read()?.user_data(LOCAL_USER, NAME)?;
        Ok(kept.and_then(|b| String::from_utf8(b).ok()).unwrap_or_else(|| LOCAL_NAME.to_string()))
    }

    /// Any name an account could have. Nothing signs in with it, so it need
    /// not be unlike the accounts' names.
    pub fn set_local_name(&self, name: &str) -> Result<String> {
        let name = crate::accounts::valid_name(name)?;
        let mut w = self.store.write()?;
        w.put_user_data(LOCAL_USER, NAME, Some(name.as_bytes()))?;
        w.commit()?;
        Ok(name)
    }

    // Profile

    pub fn profile(&self, user: u32) -> Result<UserProfile> {
        let r = self.store.read()?;
        let mut p: UserProfile = match r.user_data(user, PROFILE)? {
            Some(b) => decode_json(&b)?,
            None => UserProfile::default(),
        };
        p.has_avatar = r.user_data(user, AVATAR)?.is_some();
        Ok(p)
    }

    pub fn set_profile(&self, user: u32, patch: ProfilePatch) -> Result<UserProfile> {
        let mut p = self.profile(user)?;
        if let Some(bio) = patch.bio {
            p.bio = text(&bio, MAX_BIO, "the text about you")?;
        }
        if let Some(b) = patch.blacklist {
            p.blacklist = lines(b, "blacklist")?;
        }
        if let Some(f) = patch.follows {
            p.follows = lines(f, "followed searches")?;
        }
        if let Some(seen) = patch.follows_seen_ms {
            p.follows_seen_ms = seen.min(now_ms());
        }
        let mut w = self.store.write()?;
        if user != LOCAL_USER && w.user(user)?.is_none() {
            return Err(invalid(format!("no account {user}")));
        }
        w.put_user_data(user, PROFILE, Some(&encode_json(&UserProfile { has_avatar: false, ..p.clone() })?))?;
        w.commit()?;
        Ok(p)
    }

    /// An account's avatar and its type.
    pub fn avatar(&self, user: u32) -> Result<Option<(&'static str, Vec<u8>)>> {
        let Some(bytes) = self.store.read()?.user_data(user, AVATAR)? else { return Ok(None) };
        Ok(avatar_mime(&bytes).map(|m| (m, bytes)))
    }

    /// Set (or with `None` remove) an account's avatar: a PNG, JPEG, WebP
    /// or GIF of half a megabyte at most, told by its bytes, not its name.
    pub fn set_avatar(&self, user: u32, bytes: Option<&[u8]>) -> Result<()> {
        if let Some(b) = bytes {
            if b.len() > MAX_AVATAR {
                return Err(invalid(format!("an avatar is {} KB at most", MAX_AVATAR / 1024)));
            }
            if avatar_mime(b).is_none() {
                return Err(invalid("an avatar is a PNG, JPEG, WebP or GIF picture"));
            }
        }
        let mut w = self.store.write()?;
        if user != LOCAL_USER && w.user(user)?.is_none() {
            return Err(invalid(format!("no account {user}")));
        }
        w.put_user_data(user, AVATAR, bytes)?;
        w.commit()?;
        Ok(())
    }

    // Favourites and votes

    pub fn favourites(&self, user: u32) -> Result<RoaringBitmap> {
        bitmap(self.store.read()?.user_data(user, FAVOURITES)?)
    }

    pub fn set_favourite(&self, user: u32, file: u32, on: bool) -> Result<()> {
        let mut w = self.store.write()?;
        let mut bm = bitmap(w.user_data(user, FAVOURITES)?)?;
        let changed = if on { bm.insert(file) } else { bm.remove(file) };
        if changed {
            put_bitmap(&mut w, user, FAVOURITES, &bm)?;
            w.commit()?;
        }
        Ok(())
    }

    pub fn votes(&self, user: u32) -> Result<Votes> {
        let r = self.store.read()?;
        Ok(Votes { up: bitmap(r.user_data(user, UP)?)?, down: bitmap(r.user_data(user, DOWN)?)? })
    }

    /// A file's votes over all accounts: (up, down).
    pub fn score(&self, file: u32) -> Result<(u32, u32)> {
        Ok(self.store.read()?.post_score(file)?)
    }

    /// The votes of several files, in the order asked.
    pub fn scores(&self, files: &[u32]) -> Result<Vec<(u32, u32)>> {
        let r = self.store.read()?;
        files.iter().map(|f| Ok(r.post_score(*f)?)).collect()
    }

    /// Vote a file up (1), down (-1) or take the vote back (0). Returns
    /// the file's votes afterwards.
    pub fn vote(&self, user: u32, file: u32, vote: i8) -> Result<(u32, u32)> {
        if !(-1..=1).contains(&vote) {
            return Err(invalid("a vote is 1 (up), -1 (down) or 0 (none)"));
        }
        let mut w = self.store.write()?;
        let mut up = bitmap(w.user_data(user, UP)?)?;
        let mut down = bitmap(w.user_data(user, DOWN)?)?;
        let (mut u, mut d) = w.post_score(file)?;
        if up.remove(file) {
            u = u.saturating_sub(1);
        }
        if down.remove(file) {
            d = d.saturating_sub(1);
        }
        match vote {
            1 => {
                up.insert(file);
                u += 1;
            }
            -1 => {
                down.insert(file);
                d += 1;
            }
            _ => {}
        }
        put_bitmap(&mut w, user, UP, &up)?;
        put_bitmap(&mut w, user, DOWN, &down)?;
        w.put_post_score(file, (u, d))?;
        w.commit()?;
        Ok((u, d))
    }

    // Views and the surprise order

    /// The account opened these posts (in the viewer or on their pages).
    pub fn record_views(&self, user: u32, files: &[u32]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut w = self.store.write()?;
        let mut seen = Vec::with_capacity(SEEN.len());
        for kind in SEEN {
            seen.push(bitmap(w.user_data(user, kind)?)?);
        }
        for file in files.iter().take(MAX_VIEWS) {
            // into the first set that does not have it yet
            for level in seen.iter_mut() {
                if level.insert(*file) {
                    break;
                }
            }
        }
        for (kind, bm) in SEEN.iter().zip(&seen) {
            put_bitmap(&mut w, user, kind, bm)?;
        }
        w.commit()?;
        Ok(())
    }

    /// How often the account has opened each post: 0 to 3 (3 is "three
    /// times or more").
    pub fn view_levels(&self, user: u32) -> Result<[RoaringBitmap; 3]> {
        let r = self.store.read()?;
        Ok([bitmap(r.user_data(user, SEEN[0])?)?, bitmap(r.user_data(user, SEEN[1])?)?, bitmap(r.user_data(user, SEEN[2])?)?])
    }

    /// `candidates` in a "surprise me" order for `user`: what is most like
    /// the posts they favourited or voted up, and least looked at, first.
    ///
    /// Taste is the tags most common among the liked posts, each weighed by
    /// how telling it is (a tag half the library carries says little): a
    /// candidate's taste is the sum of the weights of those tags it has.
    /// Each time the account has opened a post takes it further down, and
    /// the liked posts themselves go last (they are known). `seed` adds a
    /// measure of chance, so asking again gives another order.
    ///
    /// With nothing liked, or no account, the order is a shuffle by `seed`.
    pub fn surprise_order(&self, user: Option<u32>, candidates: &RoaringBitmap, seed: u64) -> Result<Vec<u32>> {
        const TASTE_TAGS: usize = 48;
        const SAMPLE: u64 = 2000;
        let chance = |id: u32| (mix(seed ^ (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> 11) as f64 / (1u64 << 53) as f64;
        let (liked, down, seen) = match user {
            Some(u) => {
                let v = self.votes(u)?;
                (self.favourites(u)? | v.up, v.down, Some(self.view_levels(u)?))
            }
            None => (RoaringBitmap::new(), RoaringBitmap::new(), None),
        };
        let mut scored: Vec<(f64, u32)>;
        if liked.is_empty() {
            scored = candidates.iter().map(|id| (chance(id), id)).collect();
        } else {
            // the liked posts' commonest tags, from an even sample of them
            let step = (liked.len() / SAMPLE).max(1) as usize;
            let sample: Vec<hyrust_core::FileId> = liked.iter().step_by(step).map(hyrust_core::FileId::new).collect();
            let library = self.search_bitmap(&["system:everything".to_string()], None, None)?.len().max(1) as f64;
            let mut tags: Vec<(f64, RoaringBitmap)> = Vec::new();
            for e in self.tag_summary(None, &sample, TASTE_TAGS * 3, true)? {
                let files = self.search_bitmap(&[e.tag.to_string()], None, None).unwrap_or_default();
                if files.is_empty() {
                    continue;
                }
                let share = e.count as f64 / sample.len() as f64;
                let telling = (library / files.len() as f64).ln().max(0.0);
                if share * telling > 0.0 {
                    tags.push((share * telling, files));
                }
            }
            tags.sort_by(|a, b| b.0.total_cmp(&a.0));
            tags.truncate(TASTE_TAGS);
            let mut taste: std::collections::HashMap<u32, f64> = std::collections::HashMap::new();
            for (w, files) in &tags {
                for id in files & candidates {
                    *taste.entry(id).or_default() += w;
                }
            }
            let top = taste.values().copied().fold(0.0f64, f64::max).max(f64::MIN_POSITIVE);
            let seen = seen.unwrap_or_default();
            scored = candidates
                .iter()
                .map(|id| {
                    let like = taste.get(&id).copied().unwrap_or(0.0) / top;
                    let looked = if liked.contains(id) || down.contains(id) {
                        1.5
                    } else if seen[2].contains(id) {
                        0.8
                    } else if seen[1].contains(id) {
                        0.55
                    } else if seen[0].contains(id) {
                        0.3
                    } else {
                        0.0
                    };
                    (like - looked + 0.3 * chance(id), id)
                })
                .collect();
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        Ok(scored.into_iter().map(|(_, id)| id).collect())
    }

    // Collections

    fn collection_info(&self, id: u64, c: CollectionRecord) -> Result<CollectionInfo> {
        Ok(CollectionInfo {
            id,
            owner_name: self.user_name(c.owner)?,
            owner: c.owner,
            name: c.name,
            description: c.description,
            public: c.public,
            created_ms: c.created_ms,
            updated_ms: c.updated_ms,
            files: c.files,
        })
    }

    /// The collections `viewer` may see: their own, and others' public
    /// ones. `owner` narrows it to one account's.
    pub fn collections(&self, viewer: Option<u32>, owner: Option<u32>) -> Result<Vec<CollectionInfo>> {
        let mut out = Vec::new();
        for (id, bytes) in self.store.read()?.collections()? {
            let c: CollectionRecord = decode_json(&bytes)?;
            if owner.is_some_and(|o| o != c.owner) || !(c.public || viewer == Some(c.owner)) {
                continue;
            }
            out.push(self.collection_info(id, c)?);
        }
        out.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
        Ok(out)
    }

    pub fn collection(&self, viewer: Option<u32>, id: u64) -> Result<Option<CollectionInfo>> {
        let Some(bytes) = self.store.read()?.collection(id)? else { return Ok(None) };
        let c: CollectionRecord = decode_json(&bytes)?;
        if !(c.public || viewer == Some(c.owner)) {
            return Ok(None);
        }
        Ok(Some(self.collection_info(id, c)?))
    }

    pub fn create_collection(&self, user: u32, body: CollectionBody) -> Result<CollectionInfo> {
        let name = text(body.name.as_deref().unwrap_or_default(), 80, "a collection's name")?;
        if name.is_empty() {
            return Err(invalid("give the collection a name"));
        }
        let now = now_ms();
        let rec = CollectionRecord {
            owner: user,
            name,
            description: text(body.description.as_deref().unwrap_or_default(), MAX_BIO, "a collection's description")?,
            public: body.public.unwrap_or(false),
            created_ms: now,
            updated_ms: now,
            files: Vec::new(),
        };
        let mut w = self.store.write()?;
        let mine = w.collections()?.into_iter().filter(|(_, b)| decode_json::<CollectionRecord>(b).is_ok_and(|c| c.owner == user)).count();
        if mine >= MAX_COLLECTIONS {
            return Err(invalid(format!("an account has {MAX_COLLECTIONS} collections at most")));
        }
        let id = w.allocate_collection_id()?;
        w.put_collection(id, Some(&encode_json(&rec)?))?;
        w.commit()?;
        self.collection_info(id, rec)
    }

    /// Change one of `user`'s own collections with `f`.
    fn edit_collection(&self, user: u32, id: u64, f: impl FnOnce(&mut CollectionRecord) -> Result<()>) -> Result<CollectionInfo> {
        let mut w = self.store.write()?;
        let mut c: CollectionRecord = match w.collection(id)? {
            Some(b) => decode_json(&b)?,
            None => return Err(LibraryError::NoSuchCollection(id)),
        };
        not_anothers(&c, user, id)?;
        f(&mut c)?;
        c.updated_ms = now_ms();
        w.put_collection(id, Some(&encode_json(&c)?))?;
        w.commit()?;
        self.collection_info(id, c)
    }

    pub fn update_collection(&self, user: u32, id: u64, body: CollectionBody) -> Result<CollectionInfo> {
        self.edit_collection(user, id, |c| {
            if let Some(n) = &body.name {
                let n = text(n, 80, "a collection's name")?;
                if n.is_empty() {
                    return Err(invalid("give the collection a name"));
                }
                c.name = n;
            }
            if let Some(d) = &body.description {
                c.description = text(d, MAX_BIO, "a collection's description")?;
            }
            if let Some(p) = body.public {
                c.public = p;
            }
            Ok(())
        })
    }

    /// Add files to the end of a collection (ones already in it stay
    /// where they are), or take files out.
    pub fn collection_files(&self, user: u32, id: u64, files: &[u32], add: bool) -> Result<CollectionInfo> {
        self.edit_collection(user, id, |c| {
            if add {
                for f in files {
                    if !c.files.contains(f) {
                        c.files.push(*f);
                    }
                }
                if c.files.len() > MAX_COLLECTION_FILES {
                    return Err(invalid(format!("a collection holds {MAX_COLLECTION_FILES} files at most")));
                }
            } else {
                c.files.retain(|f| !files.contains(f));
            }
            Ok(())
        })
    }

    pub fn delete_collection(&self, user: u32, id: u64) -> Result<()> {
        let mut w = self.store.write()?;
        let c: CollectionRecord = match w.collection(id)? {
            Some(b) => decode_json(&b)?,
            None => return Err(LibraryError::NoSuchCollection(id)),
        };
        not_anothers(&c, user, id)?;
        w.put_collection(id, None)?;
        w.commit()?;
        Ok(())
    }

    // Requests for a subscription

    /// May this actor accept and deny requests? The owner's settings name
    /// the least role that may, and accounts that may whatever their role.
    pub fn may_decide_requests(&self, actor: &Actor) -> Result<bool> {
        let s = self.account_settings()?;
        // Never below user, whatever the settings say.
        let least = if s.request_role.at_least(Role::User) { s.request_role } else { Role::User };
        Ok(actor.role.at_least(least) || actor.user_id.is_some_and(|id| actor.role.at_least(Role::User) && s.request_users.contains(&id)))
    }

    fn request_info(&self, id: u64, r: RequestRecord) -> Result<SubRequestInfo> {
        Ok(SubRequestInfo {
            id,
            user_name: self.user_name(r.user)?,
            user: r.user,
            site: r.site,
            query: r.query,
            note: r.note,
            status: r.status,
            created_ms: r.created_ms,
            decided_ms: r.decided_ms,
            decided_by: r.decided_by,
            reply: r.reply,
            subscription: r.subscription,
        })
    }

    /// Requests, newest first: one account's, or everyone's.
    pub fn sub_requests(&self, of: Option<u32>) -> Result<Vec<SubRequestInfo>> {
        let mut out = Vec::new();
        for (id, bytes) in self.store.read()?.sub_requests()? {
            let r: RequestRecord = decode_json(&bytes)?;
            if of.is_none_or(|u| u == r.user) {
                out.push(self.request_info(id, r)?);
            }
        }
        out.reverse();
        Ok(out)
    }

    /// Ask for a subscription. Users and above; a few waiting at a time.
    pub fn request_subscription(&self, actor: &Actor, req: NewSubRequest) -> Result<SubRequestInfo> {
        let Some(user) = actor.user_id else { return Err(forbidden("sign in to ask for a subscription")) };
        if !actor.role.at_least(Role::User) {
            return Err(forbidden("asking for a subscription needs an approved account"));
        }
        let site = text(&req.site, 120, "the site")?;
        let query = text(&req.query, MAX_LINE, "what to subscribe to")?;
        if site.is_empty() || query.is_empty() {
            return Err(invalid("name the site and what to subscribe to there"));
        }
        let rec = RequestRecord {
            user,
            site,
            query,
            note: text(&req.note, MAX_BIO, "the note")?,
            status: SubRequestStatus::Pending,
            created_ms: now_ms(),
            decided_ms: None,
            decided_by: None,
            reply: String::new(),
            subscription: None,
        };
        let mut w = self.store.write()?;
        let mut waiting = 0;
        for (_, bytes) in w.sub_requests()? {
            let r: RequestRecord = decode_json(&bytes)?;
            if r.user == user && r.status == SubRequestStatus::Pending {
                waiting += 1;
                if r.site.eq_ignore_ascii_case(&rec.site) && r.query.eq_ignore_ascii_case(&rec.query) {
                    return Err(invalid("you have already asked for that; it is waiting"));
                }
            }
        }
        if waiting >= MAX_WAITING_REQUESTS {
            return Err(invalid(format!("{MAX_WAITING_REQUESTS} requests can wait at a time; one of yours has to be decided first")));
        }
        let id = w.allocate_sub_request_id()?;
        w.put_sub_request(id, Some(&encode_json(&rec)?))?;
        w.commit()?;
        self.emit(Change::RequestsChanged);
        self.request_info(id, rec)
    }

    /// Accept or deny a waiting request.
    pub fn decide_request(&self, actor: &Actor, id: u64, decision: SubRequestDecision) -> Result<SubRequestInfo> {
        if !self.may_decide_requests(actor)? {
            return Err(forbidden("you may not decide requests for a subscription"));
        }
        let reply = text(&decision.reply, MAX_BIO, "the reply")?;
        let mut w = self.store.write()?;
        let mut r: RequestRecord = match w.sub_request(id)? {
            Some(b) => decode_json(&b)?,
            None => return Err(invalid(format!("no request {id}"))),
        };
        if r.status != SubRequestStatus::Pending {
            return Err(invalid("that request has been decided already"));
        }
        r.status = if decision.accept { SubRequestStatus::Accepted } else { SubRequestStatus::Denied };
        r.decided_ms = Some(now_ms());
        r.decided_by = Some(actor.name.clone());
        r.reply = reply;
        r.subscription = decision.subscription.filter(|_| decision.accept);
        w.put_sub_request(id, Some(&encode_json(&r)?))?;
        let whose = w.user(r.user)?.map(|u| u.name).unwrap_or_else(|| format!("account {}", r.user));
        crate::reports::log(&mut w, actor, "requests", format!("{} {whose}'s request for a subscription", if decision.accept { "accepted" } else { "denied" }), None)?;
        w.commit()?;
        self.emit(Change::RequestsChanged);
        self.request_info(id, r)
    }

    /// Take a request back (one's own, while it waits) or clear a decided
    /// one from the list (one's own, or any for those who decide).
    pub fn delete_request(&self, actor: &Actor, id: u64) -> Result<()> {
        let mut w = self.store.write()?;
        let r: RequestRecord = match w.sub_request(id)? {
            Some(b) => decode_json(&b)?,
            None => return Ok(()),
        };
        let own = actor.user_id == Some(r.user);
        if !own && !self.may_decide_requests(actor)? {
            return Err(forbidden("that request is someone else's"));
        }
        if !own && r.status == SubRequestStatus::Pending {
            return Err(invalid("accept or deny a waiting request instead of removing it"));
        }
        w.put_sub_request(id, None)?;
        w.commit()?;
        self.emit(Change::RequestsChanged);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyrust_api_types::AccountSettings;

    fn lib() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::init(dir.path()).unwrap();
        (dir, lib)
    }

    fn account(lib: &Library, name: &str, role: Role) -> Actor {
        let u = lib.create_user(&Actor::local(), name, "password1", role).unwrap();
        Actor { role, name: name.into(), user_id: Some(u.id) }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n rest of a picture";

    #[test]
    fn a_profile_keeps_tidy_lists_and_an_avatar_that_is_a_picture() {
        let (_d, lib) = lib();
        let ann = account(&lib, "ann", Role::User).user_id.unwrap();
        assert_eq!(lib.profile(ann).unwrap(), UserProfile::default());
        let p = lib
            .set_profile(
                ann,
                ProfilePatch {
                    bio: Some("  hello  ".into()),
                    blacklist: Some(vec!["  Gore ".into(), "gore".into(), "".into(), "( a   b )".into()]),
                    follows: Some(vec!["artist:someone".into()]),
                    follows_seen_ms: None,
                },
            )
            .unwrap();
        assert_eq!(
            (p.bio.as_str(), p.blacklist.clone(), p.follows.clone()),
            ("hello", vec!["gore".to_string(), "( a b )".into()], vec!["artist:someone".to_string()])
        );
        // what is left out of a change stays
        let p = lib.set_profile(ann, ProfilePatch { bio: Some("x".into()), ..Default::default() }).unwrap();
        assert_eq!(p.blacklist.len(), 2);
        assert!(lib.set_profile(ann, ProfilePatch { bio: Some("x".repeat(MAX_BIO + 1)), ..Default::default() }).is_err());
        let too_many = (0..=MAX_LINES).map(|i| format!("t{i}")).collect();
        assert!(lib.set_profile(ann, ProfilePatch { blacklist: Some(too_many), ..Default::default() }).is_err());
        assert!(lib.set_profile(9999, ProfilePatch::default()).is_err(), "no such account");

        assert!(lib.set_avatar(ann, Some(b"<svg onload=alert(1)>")).is_err(), "told by its bytes");
        assert!(lib.set_avatar(ann, Some(&vec![0xff; MAX_AVATAR + 1])).is_err());
        lib.set_avatar(ann, Some(PNG)).unwrap();
        assert_eq!(lib.avatar(ann).unwrap().unwrap(), ("image/png", PNG.to_vec()));
        assert!(lib.profile(ann).unwrap().has_avatar);
        lib.set_avatar(ann, None).unwrap();
        assert!(lib.avatar(ann).unwrap().is_none() && !lib.profile(ann).unwrap().has_avatar);
    }

    #[test]
    fn views_count_up_to_three_and_a_surprise_without_likes_is_a_shuffle() {
        let (_d, lib) = lib();
        let ann = account(&lib, "ann", Role::User).user_id.unwrap();
        lib.record_views(ann, &[4, 5]).unwrap();
        lib.record_views(ann, &[5]).unwrap();
        for _ in 0..4 {
            lib.record_views(ann, &[6]).unwrap();
        }
        let seen = lib.view_levels(ann).unwrap().map(|b| b.iter().collect::<Vec<_>>());
        assert_eq!(seen, [vec![4, 5, 6], vec![5, 6], vec![6]], "once, twice, three times or more");

        // nothing liked: every candidate once, in an order the number decides
        let all: RoaringBitmap = (1..=200).collect();
        let a = lib.surprise_order(Some(ann), &all, 1).unwrap();
        let mut sorted = a.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (1..=200).collect::<Vec<u32>>());
        assert_eq!(a, lib.surprise_order(Some(ann), &all, 1).unwrap(), "the same number, the same order");
        assert_ne!(a, lib.surprise_order(Some(ann), &all, 2).unwrap(), "another number, another order");
        assert_ne!(a, (1..=200).collect::<Vec<u32>>());
        assert_eq!(lib.surprise_order(None, &all, 1).unwrap().len(), 200, "and for no account at all");
    }

    #[test]
    fn favourites_and_votes_are_each_accounts_own_and_scores_add_up() {
        let (_d, lib) = lib();
        let ann = account(&lib, "ann", Role::User).user_id.unwrap();
        let bob = account(&lib, "bob", Role::User).user_id.unwrap();
        lib.set_favourite(ann, 7, true).unwrap();
        lib.set_favourite(ann, 7, true).unwrap();
        lib.set_favourite(ann, 9, true).unwrap();
        lib.set_favourite(ann, 9, false).unwrap();
        assert_eq!(lib.favourites(ann).unwrap().iter().collect::<Vec<_>>(), vec![7]);
        assert!(lib.favourites(bob).unwrap().is_empty());

        assert_eq!(lib.vote(ann, 7, 1).unwrap(), (1, 0));
        assert_eq!(lib.vote(ann, 7, 1).unwrap(), (1, 0), "voting twice is one vote");
        assert_eq!(lib.vote(bob, 7, -1).unwrap(), (1, 1));
        assert_eq!(lib.vote(ann, 7, -1).unwrap(), (0, 2), "a changed mind moves the vote");
        assert_eq!(lib.vote(bob, 7, 0).unwrap(), (0, 1));
        assert!(lib.vote(ann, 7, 2).is_err());
        let v = lib.votes(ann).unwrap();
        assert!(v.up.is_empty() && v.down.contains(7));

        // removing the account takes its vote out of the score, and its favourites
        lib.delete_user(&Actor::local(), ann).unwrap();
        assert_eq!(lib.score(7).unwrap(), (0, 0));
        assert!(lib.favourites(ann).unwrap().is_empty());
    }

    #[test]
    fn collections_are_the_owners_to_change_and_others_see_only_public_ones() {
        let (_d, lib) = lib();
        let ann = account(&lib, "ann", Role::User).user_id.unwrap();
        let bob = account(&lib, "bob", Role::User).user_id.unwrap();
        assert!(lib.create_collection(ann, CollectionBody::default()).is_err(), "needs a name");
        let c = lib.create_collection(ann, CollectionBody { name: Some(" wallpapers ".into()), ..Default::default() }).unwrap();
        assert_eq!((c.name.as_str(), c.public, c.owner_name.as_str()), ("wallpapers", false, "ann"));
        let c = lib.collection_files(ann, c.id, &[5, 3, 5, 8], true).unwrap();
        assert_eq!(c.files, vec![5, 3, 8], "in the order added, each once");
        assert_eq!(lib.collection_files(ann, c.id, &[3], false).unwrap().files, vec![5, 8]);

        assert!(lib.collection(Some(bob), c.id).unwrap().is_none() && lib.collection(None, c.id).unwrap().is_none(), "private");
        assert!(lib.collections(Some(bob), None).unwrap().is_empty());
        assert!(lib.collection_files(bob, c.id, &[1], true).is_err() && lib.delete_collection(bob, c.id).is_err());
        lib.update_collection(ann, c.id, CollectionBody { public: Some(true), ..Default::default() }).unwrap();
        assert_eq!(lib.collections(Some(bob), Some(ann)).unwrap().len(), 1);
        assert!(lib.collection(None, c.id).unwrap().is_some(), "a guest sees a public one");

        lib.delete_collection(ann, c.id).unwrap();
        assert!(lib.collections(Some(ann), None).unwrap().is_empty());
        let kept = lib.create_collection(bob, CollectionBody { name: Some("b".into()), ..Default::default() }).unwrap();
        lib.create_collection(ann, CollectionBody { name: Some("a".into()), ..Default::default() }).unwrap();
        lib.delete_user(&Actor::local(), ann).unwrap();
        assert_eq!(lib.collections(Some(bob), None).unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), vec![kept.id]);
    }

    #[test]
    fn requests_wait_for_someone_the_settings_let_decide() {
        let (_d, lib) = lib();
        let ann = account(&lib, "ann", Role::User);
        let bob = account(&lib, "bob", Role::User);
        let newbie = lib.sign_up("newbie", "password1", None).unwrap().user;
        let unverified = Actor { role: Role::Unverified, name: "newbie".into(), user_id: Some(newbie.id) };
        let moderator = account(&lib, "mod", Role::Moderator);
        let ask = |site: &str, query: &str| NewSubRequest { site: site.into(), query: query.into(), note: String::new() };

        assert!(lib.request_subscription(&unverified, ask("e621", "artist")).is_err(), "not before approval");
        assert!(lib.request_subscription(&ann, ask("", "artist")).is_err());
        let r = lib.request_subscription(&ann, ask("e621", "some_artist")).unwrap();
        assert_eq!((r.status, r.user_name.as_str()), (SubRequestStatus::Pending, "ann"));
        assert!(lib.request_subscription(&ann, ask("E621", "Some_Artist")).is_err(), "asked already");
        for i in 1..MAX_WAITING_REQUESTS {
            lib.request_subscription(&ann, ask("e621", &format!("artist{i}"))).unwrap();
        }
        assert!(lib.request_subscription(&ann, ask("e621", "one too many")).is_err());
        assert_eq!(lib.sub_requests(Some(ann.user_id.unwrap())).unwrap().len(), MAX_WAITING_REQUESTS);
        assert!(lib.sub_requests(Some(bob.user_id.unwrap())).unwrap().is_empty());

        // by default moderators and above decide; a user does not
        assert!(!lib.may_decide_requests(&bob).unwrap() && lib.may_decide_requests(&moderator).unwrap());
        assert!(lib.decide_request(&bob, r.id, SubRequestDecision { accept: true, ..Default::default() }).is_err());
        // the owner can name a user who may, or raise the bar to admins
        let s = lib.account_settings().unwrap();
        lib.set_account_settings(&Actor::local(), AccountSettings { request_role: Role::Admin, request_users: vec![bob.user_id.unwrap()], ..s })
            .unwrap();
        assert!(lib.may_decide_requests(&bob).unwrap() && !lib.may_decide_requests(&moderator).unwrap());
        let done = lib.decide_request(&bob, r.id, SubRequestDecision { accept: true, reply: "added".into(), subscription: Some(4) }).unwrap();
        assert_eq!((done.status, done.decided_by.as_deref(), done.subscription), (SubRequestStatus::Accepted, Some("bob"), Some(4)));
        assert!(lib.decide_request(&bob, r.id, SubRequestDecision::default()).is_err(), "decided already");
        // one more can wait now; a denial carries no subscription
        let next = lib.request_subscription(&ann, ask("pixiv", "someone")).unwrap();
        let denied =
            lib.decide_request(&Actor::local(), next.id, SubRequestDecision { accept: false, reply: "no".into(), subscription: Some(9) }).unwrap();
        assert_eq!((denied.status, denied.subscription), (SubRequestStatus::Denied, None));

        // a waiting request is taken back by its asker only; decided ones can be cleared
        let waiting = lib.sub_requests(None).unwrap().into_iter().find(|r| r.status == SubRequestStatus::Pending).unwrap();
        assert!(lib.delete_request(&bob, waiting.id).is_err());
        lib.delete_request(&ann, waiting.id).unwrap();
        lib.delete_request(&bob, done.id).unwrap();
        assert!(lib.delete_request(&moderator, denied.id).is_err(), "not theirs, and they may not decide");
    }
}
