//! Client for a Hyrust's booru listener (port 8872 by default): what
//! someone with only booru access can reach. The same routes are also
//! served by the main listener under `/api/v1/hybooru`.

use std::collections::BTreeMap;

use hyrust_api_types::{CollectionBody, NewReport, NewSubRequest, ProfilePatch, SubRequestInfo, UserProfile};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use crate::{Client, Me, Result};

/// How far a server is with its posts' colours.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ColourProgress {
    /// The ambient colour experiment is on there.
    #[serde(default)]
    pub on: bool,
    /// `off`, `starting`, `working` or `done`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub all: u64,
}

/// One post as a listing gives it.
#[derive(Clone, Debug, Deserialize)]
pub struct Post {
    pub id: u32,
    pub sha256: String,
    #[serde(default)]
    pub extension: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub size: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Seconds.
    pub duration: Option<f64>,
    #[serde(default)]
    pub up: u64,
    #[serde(default)]
    pub down: u64,
    /// When it arrived, as an RFC 3339 time.
    #[serde(default)]
    pub posted: Option<String>,
    #[serde(default)]
    pub frames: Option<u32>,
    /// Whether it has sound; the booru sends nothing for a still (null).
    #[serde(default, deserialize_with = "null_as_false")]
    pub has_audio: bool,
    /// Its colour signature (`hyrust_core::colour`, twenty hex digits),
    /// from a server that works them out; absent while not done yet.
    #[serde(default)]
    pub colour: Option<String>,
    /// A game's or story's post: what it is (none for a file's). Its
    /// `sha256` is then a key made here (`item-<id>-<cover>`), so pictures
    /// are asked for as a file's are.
    #[serde(default)]
    pub item: Option<Box<PostItem>>,
}

/// A game (Nexus) or story (Vellum) the booru lists among the files.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PostItem {
    /// `game` or `story`.
    #[serde(default)]
    pub kind: String,
    /// Its id in Nexus or Vellum.
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub title: String,
    /// The developers, or the author.
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub site: String,
    /// A game's cover (a picture's name), empty when it has none.
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub words: u64,
    #[serde(default)]
    pub chapters: u32,
    #[serde(default)]
    pub summary: String,
    // what its own page has besides
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub chapter_titles: Vec<String>,
    #[serde(default)]
    pub rating: String,
    #[serde(default)]
    pub published: String,
    /// The wide picture over a game's page (a picture's name).
    #[serde(default)]
    pub banner: String,
    /// The story's score on its site, and its author's page there.
    #[serde(default)]
    pub score: i64,
    #[serde(default)]
    pub by_url: String,
}

/// A chapter of a story's post: its text is HTML kept to a reader's tags.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct PostChapter {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub html: String,
}

/// The key of a game's picture by its name (a game's screenshot, or cover).
pub fn item_picture_key(post: u32, name: &str) -> String {
    format!("item-{post}-{name}")
}

/// The picture a key made by [`item_picture_key`] names; None for a file's hash.
fn item_picture(key: &str) -> Option<&str> {
    key.strip_prefix("item-").and_then(|k| k.split_once('-')).map(|(_, name)| name)
}

/// A flag the server may send as null: that is false.
fn null_as_false<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    Ok(Option::<bool>::deserialize(d)?.unwrap_or(false))
}

impl Post {
    /// A game's or story's post takes its key here (see [`Post::item`]).
    fn keyed(mut self) -> Self {
        if let Some(i) = &self.item {
            self.sha256 = item_picture_key(self.id, &i.cover);
        }
        self
    }

    pub fn is_game(&self) -> bool {
        self.item.as_ref().is_some_and(|i| i.kind == "game")
    }

    pub fn is_story(&self) -> bool {
        self.item.as_ref().is_some_and(|i| i.kind == "story")
    }

    pub fn is_video(&self) -> bool {
        self.mime.starts_with("video") || matches!(self.extension.trim_start_matches('.').to_ascii_lowercase().as_str(), "mp4" | "webm" | "mkv" | "mov" | "m4v" | "avi")
    }

    /// Anything that is not a still picture: videos, and animations
    /// (more than one frame, or a length).
    pub fn is_moving(&self) -> bool {
        self.is_video() || self.frames.unwrap_or(0) > 1 || self.duration.unwrap_or(0.0) > 0.0
    }

    /// When it arrived, in milliseconds since 1970; 0 when not said.
    pub fn posted_ms(&self) -> u64 {
        self.posted.as_deref().and_then(rfc3339_ms).unwrap_or(0)
    }
}

/// An RFC 3339 time in UTC ("2026-12-08T10:11:12.5Z", as the server
/// writes them) as milliseconds since 1970.
fn rfc3339_ms(s: &str) -> Option<u64> {
    let (date, time) = s.trim_end_matches('Z').split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':');
    let (h, min, sec) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?, t.next()?.parse::<f64>().ok()?);
    // days from the civil date (Howard Hinnant's algorithm)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(((days * 24 + h) * 60 + min) * 60_000 + (sec * 1000.0) as i64).ok()
}

/// A post as its own page has it: with its tags (each with how many
/// posts carry it), where it came from and its score.
#[derive(Clone, Debug, Deserialize)]
pub struct PostDetail {
    #[serde(flatten)]
    pub post: Post,
    #[serde(default)]
    pub tags: BTreeMap<String, u64>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub rating: Option<f64>,
}

/// What a listing draws from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Place {
    /// Every post.
    #[default]
    All,
    /// New posts of the searches the account follows.
    Feed,
    Favourites,
    Collection(u64),
}

/// The account behind a credential, as `/api/me` names it.
#[derive(Clone, Debug, Deserialize)]
pub struct User {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub role: String,
    /// The one person of a Hyrust that takes no sign-in.
    #[serde(default)]
    pub local: bool,
}

/// What an account keeps: its profile, favourites, votes and reports. A
/// key or a guest has no `user` and keeps nothing.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Account {
    pub user: Option<User>,
    pub profile: UserProfile,
    pub favourites: Vec<u32>,
    pub up: Vec<u32>,
    pub down: Vec<u32>,
    /// Let in: may vote, report and ask for subscriptions.
    pub approved: bool,
    pub reported: Vec<u32>,
    pub has_recovery_code: bool,
}

/// A named list of posts.
#[derive(Clone, Debug, Deserialize)]
pub struct Collection {
    pub id: u64,
    pub owner: u32,
    #[serde(default)]
    pub owner_name: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub public: bool,
    /// How many of its posts this caller may see.
    #[serde(default)]
    pub count: u64,
    pub cover: Option<Post>,
    /// Its posts: given for the caller's own, and for one asked for alone.
    #[serde(default)]
    pub files: Vec<u32>,
}

/// Someone's page.
#[derive(Clone, Debug, Deserialize)]
pub struct UserPage {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub bio: String,
    #[serde(default)]
    pub has_avatar: bool,
    #[serde(default)]
    pub collections: Vec<Collection>,
    #[serde(default)]
    pub is_me: bool,
}

/// What the booru's event stream says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BooruEvent {
    /// The stream is open.
    Hello,
    /// Something broad changed: read everything again.
    Resync,
    /// A keep-alive.
    Alive,
    /// Posts changed (their tags, say). `domain`: they moved in or out
    /// of what is listed (trashed, restored).
    Changed { ids: Vec<u32>, domain: bool },
    Added(Vec<u32>),
    /// Gone for good.
    Purged(Vec<u32>),
}

/// One page of a listing. `tags` (the page's most common tags, each with
/// how many files carry it) is only sent with the first page.
#[derive(Clone, Debug, Deserialize)]
pub struct Posts {
    pub posts: Vec<Post>,
    pub total: u64,
    #[serde(rename = "pageSize")]
    pub page_size: usize,
    #[serde(default)]
    pub tags: Vec<(String, u64)>,
    /// The server works out the posts' colours (newer servers): the app
    /// then leaves it to it.
    #[serde(default)]
    pub colours: bool,
}

#[derive(Clone)]
pub struct Booru {
    inner: Client,
}

impl Booru {
    /// `server` is the booru's root, e.g. `http://nas:8872`. `credential`
    /// is an access key or an account's session token; none for a guest.
    pub fn new(server: &str, credential: Option<&str>) -> Result<Self> {
        let inner = Client::new(server, credential)?;
        inner.set_base(inner.server());
        Ok(Self { inner })
    }

    pub fn server(&self) -> String {
        self.inner.base()
    }

    /// As [`Client::within`].
    pub fn within(&self, d: std::time::Duration) -> Self {
        Self { inner: self.inner.within(d) }
    }

    /// As [`Client::switch_to`], for the booru's root.
    pub fn switch_to(&self, server: &str) -> Result<()> {
        let trimmed = server.trim().trim_end_matches('/');
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Err(crate::ClientError::Url(server.to_string()));
        }
        self.inner.set_base(trimmed.to_string());
        Ok(())
    }

    /// Sign in to an account; gives the session token to connect with.
    pub fn login(&self, name: &str, password: &str) -> Result<String> {
        self.inner.login(name, password)
    }

    /// [`Self::login`], telling the server what is signing in.
    pub fn login_from(&self, name: &str, password: &str, device: &str) -> Result<String> {
        self.inner.login_from(name, password, device)
    }

    /// A new account: see [`Client::sign_up`].
    pub fn sign_up(&self, name: &str, password: &str, invite: Option<&str>) -> Result<bool> {
        self.inner.sign_up(name, password, invite)
    }

    /// A forgotten password: see [`Client::recover`].
    pub fn recover(&self, name: &str, code: &str, password: &str) -> Result<String> {
        self.inner.recover(name, code, password)
    }

    pub fn logout(&self) -> Result<()> {
        self.inner.logout()
    }

    /// Who this credential is here. Fails with 401 when the booru wants a
    /// sign-in and has none.
    pub fn me(&self) -> Result<Me> {
        self.inner.me()
    }

    /// A page of posts (pages count from 0) for a query in the booru's
    /// syntax; empty for everything.
    pub fn posts(&self, query: &str, page: usize) -> Result<Posts> {
        self.inner.get_json("/api/post", &[("query", query.to_string()), ("page", page.to_string())])
    }

    /// A page of what a place lists, in the order `surprise` gives when
    /// there is one (see [`Self::posts`] for the rest).
    /// `kind` is what it holds: `all`, `art`, `games` or `stories`.
    pub fn listing(&self, query: &str, page: usize, place: Place, surprise: Option<u64>, kind: &str) -> Result<Posts> {
        let mut q = vec![("query", query.to_string()), ("page", page.to_string()), ("kind", kind.to_string())];
        match place {
            Place::All => {}
            Place::Feed => q.push(("feed", "true".to_string())),
            Place::Favourites => q.push(("favourites", "true".to_string())),
            Place::Collection(id) => q.push(("collection", id.to_string())),
        }
        if let Some(n) = surprise {
            q.push(("surprise", n.to_string()));
        }
        let mut got: Posts = self.inner.get_json("/api/post", &q)?;
        got.posts = got.posts.into_iter().map(Post::keyed).collect();
        Ok(got)
    }

    /// When the server was running (`/api/uptime`); an error from a
    /// server older than it.
    pub fn uptime(&self) -> Result<hyrust_api_types::UptimeReport> {
        self.inner.get_json("/api/uptime", &[])
    }

    /// One post with its tags. A post that is not there (or not for this
    /// caller) is `None`.
    pub fn post(&self, id: u32) -> Result<Option<PostDetail>> {
        match self.inner.get_json::<PostDetail>(&format!("/api/post/{id}"), &[]) {
            Ok(mut post) => {
                post.post = post.post.keyed();
                Ok(Some(post))
            }
            Err(crate::ClientError::Api { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A chapter (from 0) of the story a post is.
    pub fn story_chapter(&self, post: u32, at: usize) -> Result<PostChapter> {
        self.inner.get_json(&format!("/api/story/{post}/chapters/{at}"), &[])
    }

    /// The picture kept of a story's author, if there is one.
    pub fn story_author_image(&self, post: u32) -> Result<Vec<u8>> {
        self.inner.get_bytes(&format!("/api/story/{post}/author-image"))
    }

    /// Every post a query finds, ids only. A query that cannot be read
    /// finds nothing.
    pub fn ids(&self, query: &str) -> Result<Vec<u32>> {
        let found: serde_json::Value = self.inner.get_json("/api/ids", &[("query", query.to_string())])?;
        Ok(found["ids"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64().map(|n| n as u32)).collect()).unwrap_or_default())
    }

    /// The tags with `part` anywhere in them, the most used first.
    pub fn tags_like(&self, part: &str) -> Result<Vec<(String, u64)>> {
        let found: serde_json::Value = self.inner.get_json("/api/tags", &[("query", format!("*{part}*"))])?;
        let mut tags: Vec<(String, u64)> = found["tags"].as_object().map(|m| m.iter().map(|(tag, n)| (tag.clone(), n.as_u64().unwrap_or(0))).collect()).unwrap_or_default();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(tags)
    }

    // What an account keeps

    fn send<T: DeserializeOwned>(&self, method: reqwest::Method, path: &str, body: Option<serde_json::Value>) -> Result<T> {
        let mut rb = self.inner.http.request(method, self.inner.url(path));
        if let Some(body) = body {
            rb = rb.json(&body);
        }
        Ok(Client::check(self.inner.auth(rb).send()?)?.json()?)
    }

    fn told(&self, method: reqwest::Method, path: &str, body: Option<serde_json::Value>) -> Result<()> {
        self.send::<serde_json::Value>(method, path, body).map(|_| ())
    }

    /// Who this is to the booru, and what they keep.
    pub fn account(&self) -> Result<Account> {
        self.inner.get_json("/api/me", &[])
    }

    // presence and direct messages (an experiment)

    /// Everyone let in, online first, with when they were last seen.
    pub fn presence(&self) -> Result<Vec<hyrust_api_types::PresenceInfo>> {
        self.inner.get_json("/api/presence", &[])
    }

    /// How far the server is with the posts' colours (`/api/colours`, the
    /// ambient colour experiment); an error from a server older than it.
    pub fn colour_progress(&self) -> Result<ColourProgress> {
        self.inner.get_json("/api/colours", &[])
    }

    /// Who may open which page, which experiments are on, and whether
    /// this caller may change that.
    pub fn access(&self) -> Result<hyrust_api_types::AccessInfo> {
        self.inner.get_json("/api/access", &[])
    }

    pub fn set_access(&self, rules: &hyrust_api_types::AccessRules) -> Result<hyrust_api_types::AccessInfo> {
        self.send(reqwest::Method::PUT, "/api/access", Some(serde_json::to_value(rules).unwrap_or_default()))
    }

    pub fn set_presence(&self, patch: &hyrust_api_types::PresencePatch) -> Result<hyrust_api_types::PresenceInfo> {
        self.send(reqwest::Method::PUT, "/api/me/presence", Some(serde_json::to_value(patch).unwrap_or_default()))
    }

    /// One's conversations, the latest first.
    pub fn conversations(&self) -> Result<Vec<hyrust_api_types::ConversationInfo>> {
        self.inner.get_json("/api/messages", &[])
    }

    /// The thread with `user`, oldest first (what came is marked read).
    pub fn thread(&self, user: u32) -> Result<Vec<hyrust_api_types::MessageInfo>> {
        self.inner.get_json(&format!("/api/messages/{user}"), &[])
    }

    pub fn send_message(&self, user: u32, body: &str) -> Result<hyrust_api_types::MessageInfo> {
        self.send(reqwest::Method::POST, &format!("/api/messages/{user}"), Some(serde_json::to_value(hyrust_api_types::NewMessage { body: body.to_string() }).unwrap_or_default()))
    }

    /// One's friends and the requests waiting.
    pub fn friends(&self) -> Result<hyrust_api_types::FriendsInfo> {
        self.inner.get_json("/api/friends", &[])
    }

    /// Ask someone to be friends, or accept their request: whether you
    /// are friends now.
    pub fn befriend(&self, user: u32) -> Result<bool> {
        let said: serde_json::Value = self.send(reqwest::Method::POST, &format!("/api/friends/{user}"), None)?;
        Ok(said["friends"].as_bool().unwrap_or(false))
    }

    /// Unfriend, decline or withdraw.
    pub fn unfriend(&self, user: u32) -> Result<()> {
        let res = self.inner.auth(self.inner.http.delete(self.inner.url(&format!("/api/friends/{user}")))).send()?;
        Client::check(res).map(drop)
    }

    /// Approved accounts whose name has `like` in it.
    pub fn people(&self, like: &str) -> Result<Vec<hyrust_api_types::Person>> {
        self.inner.get_json("/api/people", &[("like", like.to_string())])
    }

    /// What of the owner's game library this account sees.
    pub fn games_access(&self) -> Result<hyrust_api_types::GamesAccess> {
        self.inner.get_json("/api/games/access", &[])
    }

    pub fn shared_games(&self, search: &hyrust_api_types::GameSearch) -> Result<hyrust_api_types::SharedGameList> {
        self.send(reqwest::Method::POST, "/api/games/search", Some(serde_json::to_value(search).unwrap_or_default()))
    }

    pub fn shared_game(&self, id: u64) -> Result<hyrust_api_types::SharedGame> {
        self.inner.get_json(&format!("/api/games/{id}"), &[])
    }

    /// A shared game's picture, by its name.
    pub fn shared_game_image(&self, name: &str) -> Result<Vec<u8>> {
        self.inner.get_bytes(&format!("/api/games/images/{}", crate::segment(name)))
    }

    pub fn set_profile(&self, patch: &ProfilePatch) -> Result<UserProfile> {
        self.send(reqwest::Method::PATCH, "/api/me/profile", Some(serde_json::to_value(patch).unwrap_or_default()))
    }

    /// The local person's name (a Hyrust without sign-in); gives it as kept.
    pub fn set_name(&self, name: &str) -> Result<String> {
        let said: serde_json::Value = self.send(reqwest::Method::PUT, "/api/me/name", Some(json!({ "name": name })))?;
        Ok(said["name"].as_str().unwrap_or(name).to_string())
    }

    /// The account's picture: the bytes of a PNG, JPEG, WebP or GIF.
    pub fn set_avatar(&self, picture: Vec<u8>) -> Result<()> {
        let rb = self.inner.http.put(self.inner.url("/api/me/avatar")).body(picture);
        Client::check(self.inner.auth(rb).send()?).map(|_| ())
    }

    pub fn delete_avatar(&self) -> Result<()> {
        self.told(reqwest::Method::DELETE, "/api/me/avatar", None)
    }

    pub fn avatar(&self, user: u32) -> Result<Vec<u8>> {
        self.inner.get_bytes(&format!("/api/users/{user}/avatar"))
    }

    pub fn user(&self, id: u32) -> Result<UserPage> {
        self.inner.get_json(&format!("/api/users/{id}"), &[])
    }

    pub fn favourite(&self, post: u32, on: bool) -> Result<()> {
        self.told(if on { reqwest::Method::PUT } else { reqwest::Method::DELETE }, &format!("/api/post/{post}/favourite"), None)
    }

    /// Vote 1, -1 or 0 (none); gives the post's votes up and down after.
    pub fn vote(&self, post: u32, vote: i8) -> Result<(u64, u64)> {
        let said: serde_json::Value = self.send(reqwest::Method::PUT, &format!("/api/post/{post}/vote"), Some(json!({ "vote": vote })))?;
        Ok((said["up"].as_u64().unwrap_or(0), said["down"].as_u64().unwrap_or(0)))
    }

    /// The posts this account opened, for "surprise me" to put the rest first.
    pub fn views(&self, ids: &[u32]) -> Result<()> {
        self.told(reqwest::Method::POST, "/api/me/views", Some(json!({ "ids": ids })))
    }

    /// Report a post to the staff, or take the report back.
    pub fn report(&self, post: u32, report: Option<&NewReport>) -> Result<()> {
        match report {
            Some(r) => self.told(reqwest::Method::PUT, &format!("/api/post/{post}/report"), Some(serde_json::to_value(r).unwrap_or_default())),
            None => self.told(reqwest::Method::DELETE, &format!("/api/post/{post}/report"), None),
        }
    }

    // Collections

    /// The collections this caller may see; only their own with `mine`.
    pub fn collections(&self, mine: bool) -> Result<Vec<Collection>> {
        #[derive(Deserialize)]
        struct All {
            collections: Vec<Collection>,
        }
        let query: Vec<(&str, String)> = if mine { vec![("mine", "true".to_string())] } else { Vec::new() };
        Ok(self.inner.get_json::<All>("/api/collections", &query)?.collections)
    }

    pub fn collection(&self, id: u64) -> Result<Collection> {
        self.inner.get_json(&format!("/api/collections/{id}"), &[])
    }

    pub fn create_collection(&self, body: &CollectionBody) -> Result<Collection> {
        self.send(reqwest::Method::POST, "/api/collections", Some(serde_json::to_value(body).unwrap_or_default()))
    }

    pub fn update_collection(&self, id: u64, body: &CollectionBody) -> Result<Collection> {
        self.send(reqwest::Method::PATCH, &format!("/api/collections/{id}"), Some(serde_json::to_value(body).unwrap_or_default()))
    }

    pub fn delete_collection(&self, id: u64) -> Result<()> {
        self.told(reqwest::Method::DELETE, &format!("/api/collections/{id}"), None)
    }

    /// Put posts into a collection and take others out; gives it as it is after.
    pub fn collection_files(&self, id: u64, add: &[u32], remove: &[u32]) -> Result<Collection> {
        self.send(reqwest::Method::POST, &format!("/api/collections/{id}/files"), Some(json!({ "add": add, "remove": remove })))
    }

    // Subscription requests, the account's own

    pub fn requests(&self) -> Result<Vec<SubRequestInfo>> {
        self.inner.get_json("/api/requests", &[])
    }

    pub fn create_request(&self, body: &NewSubRequest) -> Result<()> {
        self.told(reqwest::Method::POST, "/api/requests", Some(serde_json::to_value(body).unwrap_or_default()))
    }

    pub fn delete_request(&self, id: u64) -> Result<()> {
        self.told(reqwest::Method::DELETE, &format!("/api/requests/{id}"), None)
    }

    // The account's password

    pub fn change_password(&self, old: &str, new: &str) -> Result<()> {
        self.told(reqwest::Method::POST, "/auth/password", Some(json!({ "old": old, "new": new })))
    }

    /// Make a recovery code (replacing any before it); shown this once.
    pub fn recovery_code(&self, password: &str) -> Result<String> {
        let said: serde_json::Value = self.send(reqwest::Method::POST, "/auth/recovery-code", Some(json!({ "password": password })))?;
        Ok(said["recovery_code"].as_str().unwrap_or_default().to_string())
    }

    /// Read the booru's event stream, handing each event to `on` until it
    /// says to stop (false) or the stream ends.
    pub fn events(&self, mut on: impl FnMut(BooruEvent) -> bool) -> Result<()> {
        use std::io::BufRead;
        let rb = self.inner.http.get(self.inner.url("/api/events")).header(reqwest::header::ACCEPT, "text/event-stream");
        let res = Client::check(self.inner.auth(rb).send()?)?;
        let (mut name, mut data) = (String::new(), String::new());
        for line in std::io::BufReader::new(res).lines() {
            let line = line?;
            let event = if line.is_empty() {
                let change = || {
                    let v: serde_json::Value = serde_json::from_str(&data).unwrap_or_default();
                    let ids: Vec<u32> = v["change"]["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect()).unwrap_or_default();
                    (ids, v["change"]["field"].as_str() == Some("domain"))
                };
                let event = match name.as_str() {
                    "hello" => Some(BooruEvent::Hello),
                    "resync" => Some(BooruEvent::Resync),
                    "files_changed" => {
                        let (ids, domain) = change();
                        Some(BooruEvent::Changed { ids, domain })
                    }
                    // a file added to what is listed by a change of domain is told as one
                    "files_added" => {
                        let (ids, domain) = change();
                        Some(if domain { BooruEvent::Changed { ids, domain } } else { BooruEvent::Added(ids) })
                    }
                    "files_purged" => Some(BooruEvent::Purged(change().0)),
                    _ => None,
                };
                name.clear();
                data.clear();
                event
            } else if line.starts_with(':') {
                Some(BooruEvent::Alive)
            } else {
                if let Some(value) = line.strip_prefix("event:") {
                    name = value.trim().to_string();
                } else if let Some(value) = line.strip_prefix("data:") {
                    data.push_str(value.strip_prefix(' ').unwrap_or(value));
                }
                None
            };
            if let Some(event) = event
                && !on(event)
            {
                break;
            }
        }
        Ok(())
    }

    /// The tags that begin with `prefix`, the most used first, each with
    /// how many posts carry it.
    pub fn tags(&self, prefix: &str) -> Result<Vec<(String, u64)>> {
        let found: serde_json::Value = self.inner.get_json("/api/tags", &[("query", format!("{prefix}*"))])?;
        let mut tags: Vec<(String, u64)> = found["tags"].as_object().map(|m| m.iter().map(|(tag, n)| (tag.clone(), n.as_u64().unwrap_or(0))).collect()).unwrap_or_default();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(tags)
    }

    /// A game's picture by its key: its own (Nexus keeps it small enough
    /// to stand for every copy). A story, or a game with no cover, has none.
    fn item_bytes(&self, name: &str) -> Result<Vec<u8>> {
        if name.is_empty() {
            return Err(crate::ClientError::Api { status: 404, message: "no picture".into() });
        }
        self.inner.get_bytes(&format!("/api/item-image/{name}"))
    }

    pub fn thumbnail(&self, sha256: &str) -> Result<Vec<u8>> {
        if let Some(name) = item_picture(sha256) {
            return self.item_bytes(name);
        }
        self.inner.get_bytes(&format!("/files/t{sha256}"))
    }

    /// The reduced copy shown in a viewer.
    pub fn preview(&self, sha256: &str) -> Result<Vec<u8>> {
        if let Some(name) = item_picture(sha256) {
            return self.item_bytes(name);
        }
        self.inner.get_bytes(&format!("/files/p{sha256}"))
    }

    pub fn file(&self, sha256: &str) -> Result<Vec<u8>> {
        if let Some(name) = item_picture(sha256) {
            return self.item_bytes(name);
        }
        self.inner.get_bytes(&format!("/files/f{sha256}"))
    }

    /// A file from `start` on, as it comes: what a player reads.
    pub fn file_from(&self, sha256: &str, start: u64) -> Result<Box<dyn std::io::Read + Send>> {
        self.inner.bytes_from(&format!("/files/f{sha256}"), start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_is_read() {
        // as the booru sends a picture: no length, and no word on sound
        let post: Post = serde_json::from_str(r#"{"id":7,"hash":"ab","sha256":"ab","extension":".png","mime":"image/png","posted":"2026-12-08T10:00:00Z","size":10,"width":4,"height":3,"duration":null,"frames":1,"has_audio":null,"up":0,"down":0}"#).expect("a still");
        assert!(!post.has_audio && post.duration.is_none() && !post.is_video());
    }

    #[test]
    fn times_are_read() {
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_ms("2000-03-01T00:00:01.5Z"), Some(951_868_801_500));
        assert_eq!(rfc3339_ms("nonsense"), None);
    }
}
