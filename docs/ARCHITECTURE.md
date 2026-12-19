# Hyrust Architecture

Hyrust is a ground-up rebuild of the [Hydrus Network](https://hydrusnetwork.github.io/hydrus/)
media manager in Rust. It is not a port. Where Hydrus's design causes known
pain (hours-long cache rebuilds, one database thread, tens-of-gigabyte
SQLite files, slow duplicate search), Hyrust changes the design. Where Hydrus
got it right (a content-addressed file store, namespaced tags, siblings and
parents, the downloader model, the Client API ecosystem), Hyrust stays
compatible.

This document describes how the pieces fit and why. The API reference is at
the end; `README.md` covers installing and running.

## Goals

1. **One core, several ways to run it.** `hyrustd` is a headless daemon for a
   server or NAS; the desktop app (`hyrust-desktop`) starts the same daemon
   from a tray icon. The web app is the interface for both.
2. **Bring a Hydrus library across losslessly**, including adopting the file
   store in place, without re-hashing or copying files.
3. **Stay compatible** with the Hydrus Client API and Hydrus's downloader
   objects, so existing tools and downloaders keep working.
4. **Pure Rust**, buildable without a C compiler on every target (see the
   dependency policy).

## Where Hydrus is slow

| Pain | Cause in Hydrus | Hyrust answer |
|---|---|---|
| Multi-tag search | Row-per-mapping joins in SQLite, plus per-service cache tables | A Roaring bitmap per tag; search is bitmap algebra |
| Autocomplete counts | Counting rows, cached in more tables | Bitmap cardinality |
| Cache regeneration takes hours | Many derived tables rebuilt through SQL | A canonical log; indexes rebuilt by a parallel pass |
| Everything queues behind the database | The Python GIL plus one database connection | One writer, concurrent readers, work on a thread pool |
| Duplicate search | A VP-tree walked through SQL rows | In-memory comparison of 64-bit perceptual hashes |
| Siblings and parents | Display-tag tables rebuilt on every rule change | Rules resolved once and applied at search time |

## Workspace layout

```
crates/
  hyrust-core        hashes, tags, mime, file store layout, domain types
  hyrust-store       redb schema, mappings log, transactions
  hyrust-index       roaring bitmaps, tag FST, wildcards, search, display rules
  hyrust-media       decoders, thumbnails, perceptual hash, ffmpeg sidecar
  hyrust-library     the library: imports, edits, pages, jobs, accounts, rules
  hyrust-jobs        background job runner (imports, downloads, subscriptions)
  hyrust-net         HTTP fetcher: pure-Rust TLS, cookies, routes, bandwidth
  hyrust-downloader  Hydrus downloader objects and built-in site support
  hyrust-api         native API, Hydrus-compatible API, Hybooru API, booru
  hyrust-api-types   wire types shared by server, client and web app
  hyrust-migrate     Hydrus database importer
  hyrust-sqlite      read-only SQLite file reader (for the importer)
  hyrust-client      blocking Rust client for the native API
  hyrustd            the daemon
  hyrust-cli         the `hyrust` command-line tool
  hyrust-mcp         Model Context Protocol server for AI agents
  hyrust-desktop     tray app that runs the daemon (Windows, macOS, Linux)
  hyrust-localize    offline RPG Maker MV/MZ translation for Nexus through a local Ollama (desktop app only)
  hyrust-connect     one window onto a Hyrust elsewhere and its booru, with saved connections (Windows); no daemon, no new dependencies (wry and windows-sys as hyrust-desktop)
apps/
  web                management app (Vite, React, TypeScript)
  booru              booru front end, built into hyrustd
extension/           browser extension that sends login cookies to the daemon
packaging/           installer and app bundle files for releases
```

## Storage model

### Canonical store

`redb`, a pure-Rust ACID key-value store: one file, one writer, many readers.
It holds files (dense `u32` ids with hashes, size, mime, dimensions,
duration, frames, audio, import and modified times), the hash indexes
(SHA256, MD5, SHA1, BLAKE3), interned tags, an append-only mappings log
(service, tag, file, add or remove, time), services, URLs, notes, ratings,
duplicate relationships, pages, jobs, subscriptions, settings and accounts.
Everything in the derived layer can be rebuilt from it. The schema version
is checked on open and upgraded in place.

### Derived index

- One Roaring bitmap of file ids per (tag service, tag), loaded on demand
  behind a cache. Search is `AND`, `OR` and `AND NOT`.
- One bitmap per file domain (my files, trash, inbox); searching a domain
  is one more `AND`.
- An FST over tag strings for prefix, namespace and wildcard lookups.
- A numeric range index per sort field, so sorting never reads file records.

### Why not SQL

Hydrus's hot paths are set membership and set algebra, which a bitmap index
answers directly. Giving up ad hoc SQL buys an index that is far smaller and
faster and rebuilds in minutes. The Hydrus importer is the only place that
reads SQL files, and it only scans whole tables, so it uses `hyrust-sqlite`,
a small pure-Rust reader of the SQLite file format validated row for row
against `sqlite3`.

## Search

Terms are tags (`species:cat`), negations (`-tag`), namespaces
(`species:*`), wildcards and system predicates (`system:inbox`,
`system:filetype=video`, `system:size>10mb`, `system:imported<7d`,
`system:job=<id>`, ...). The tag domain defaults to every tag service at
once ("all known tags"), as in Hydrus.

- **Wildcards.** `*` matches any run of characters. A pattern that does not
  start with `*` may match from the start of any word in a tag (after a
  space, `_`, `/` or `(`): `male*` finds "male", "male focus" and "solo
  male" but not "female", which `*male*` finds.
- **Spaces and underscores** are the same character to whoever searches:
  booru front ends write tags with underscores, Hydrus with spaces, and
  imported tags keep either. Wildcards treat them alike and an exact tag is
  looked up under both spellings.
- **Siblings and parents.** Storage tags are what a file was given and are
  never rewritten. Display tags fold the rules in: a sibling collapses onto
  its ideal, parents add their ancestors. Rules live per tag service in the
  store; `hyrust_index::DisplayRules` resolves them once per set of services
  (chains followed, loops cut) and searching a tag matches its whole
  sibling group and its descendants.

## Media pipeline

- **Hashing:** SHA256, MD5, SHA1 and BLAKE3 in one pass on a `rayon` pool.
  SHA256 is the public identity, as in Hydrus and on boorus.
- **Mime:** magic bytes, with Hydrus's mime enumeration as the canonical list
  so migrated metadata maps one to one.
- **Images and thumbnails:** `image` with pure-Rust decoders, `jxl-oxide` for
  JPEG XL, `fast_image_resize`. Thumbnails are lossy WebP behind a
  `ThumbnailEncoder` trait (`webp-lossy` by default, `zenwebp` as an opt-in
  feature, JPEG as the fallback), stored in a `t00`-`tff` fan-out.
- **Perceptual hash:** the same 64-bit DCT hash as Hydrus (OpenCV's grey
  conversion and `INTER_AREA` resampling reproduced, Hydrus's alpha rule,
  median of 63 coefficients), so migrated hashes compare with new ones.
  Checked against Hydrus's own code on synthetic images.
- **Video:** an in-house ffmpeg sidecar: `ffprobe` for size, rotation,
  duration and audio, `ffmpeg` for a frame at 35% of the duration. At most
  two run at once, each with a timeout.

## File store

Content-addressed, with Hydrus's layout: `f00` to `fff` folders keyed by the
first two hex digits of the SHA256, the file named by the full hash plus
extension. A Hydrus `client_files` folder can therefore be adopted in place.
Files are written to a temporary name and renamed into place, so a reader
never sees half a file and a crash leaves nothing partial behind.

## The daemon and its APIs

`hyrustd` is the only process that opens the store (the store takes an
exclusive lock). Everything else, including the CLI's remote mode, the web
app, the booru, agents and Hydrus tools, goes through its APIs:

- **Native API** under `/api/v1` (axum), typed by `hyrust-api-types`, whose
  TypeScript bindings the web app uses.
- **Live changes.** Every committed change (files added, tags, inbox, trash,
  purge, pages, jobs, subscriptions, rules) is announced on `GET /events` as
  server-sent events the moment the transaction lands, with the files a
  caller may not see cut out. Clients refetch only what an event names.
- **Pages live in the library:** a page (tab) is a named search, stored with
  `PUT /pages/{id}`, so the same tabs show on every device.
- **Arranging edits import times:** dragging files into order moves their
  import times next to an anchor, so the order holds in every viewer that
  sorts by import time.
- **Hydrus Client API compatibility:** a second router on its own listener
  (Hydrus's port 45869 by default) speaks the Hydrus Client API, with its
  headers, session keys, permission numbers, services object and file
  metadata, so Hydrus Companion, Hydrus Web and scripts work unchanged.
- **Hybooru-compatible API** under `/api/v1/hybooru` for booru front ends
  written for Hybooru, plus an unpaged id search and a booru-shaped event
  stream (see the booru).
- **Compression:** the web app, the API and the booru are gzipped (text,
  JSON, JavaScript and SVG over 1 KB); pictures, video, thumbnail packs, the
  event stream and byte ranges are left alone.

## Accounts, roles and content rules

People have one of six roles, ordered: guest (anyone not signed in),
unverified (an account nobody has approved yet: it can sign in and has a
profile, and otherwise sees what a guest sees, in the booru only), user,
moderator, admin and a single owner.

- Passwords are Argon2id. Signing in gives a random session token (`hys_`
  prefix) stored as a hash, sent as a header or the `hyrust_session` cookie,
  so signing out and disabling an account take effect at once.
- **Sign-up** creates a user, or with approval on an unverified account
  that a moderator approves (it becomes a user) or turns down (it is
  removed). Approval and invite codes are separate switches: with both
  on, a valid code makes a user at once and no code waits for a moderator. Invites carry a use limit and an expiry.
- **Who may do what:** moderators approve sign-ups; admins move users to and
  from moderator, disable or remove them and make invites; the owner can
  also make admins and pass ownership on.
- **Access keys** (for scripts and agents) carry any subset of Hydrus's
  fourteen Client API permissions plus a role.
- **Accounts from other services:** OpenID Connect sign-in (authorization
  code with PKCE; groups map to roles), trusted proxy headers from listed
  addresses, and a sync endpoint another service can push accounts to. No
  outside source can make an owner.
- **What accounts keep** (for the booru): a profile (a few words, an avatar
  told by its bytes to be a PNG, JPEG, WebP or GIF of at most 512 KB, a
  tag blacklist and followed searches), favourites and up/down votes
  (bitmaps per account; a post's score is kept beside them and changed in
  the same transaction), collections (ordered lists of files, private until
  made public) and requests for a subscription. Any signed-in account keeps
  a profile, favourites and private collections; votes, public collections
  and requests need a user or above. A request waits until someone the
  account settings let decide accepts or denies it: a least role
  (moderator unless changed) and any accounts named beside it. Removing an
  account removes all of it and takes its votes out of the scores. The
  app's accounts page lists the requests for those who decide them;
  accepting can add the query to a subscription in the same step. The
  booru's listing applies the caller's blacklist on the server and can be
  narrowed to favourites, a collection or the feed of followed searches;
  none of it shows a file the content rules hide.
- **Content rules** hide files from callers by tag and scope (guests, users,
  non-admins, or particular keys). The hidden set is computed per request
  from cached tag bitmaps and subtracted from every search, listing, event
  and file route, so it can never go stale.
- **Tagging rules** keep callers from tagging files they can still see, by
  the site in a file's recorded urls, by subscription (one of the file's
  urls is among those the subscription's checks came across) or by tag,
  with the same scopes. They
  are checked inside every tag edit (native API, Hydrus-compatible API, and
  so MCP): one file is refused, a batch skips the held files and reports
  how many. A caller no rule names pays nothing for the check.

## The booru

`hyrustd` also serves a booru on its own port (8872 by default,
`--booru-bind`, `--no-booru`): an e621-style front end with a tag sidebar,
layout settings, a post viewer and stream mode. Its pages (`apps/booru/`)
are built into the binary; `--booru-dir` serves them from a folder instead.
It uses the Hybooru-compatible API, the account routes a visitor needs
(sign in, sign up with an invite field, single sign-on) and lets guests
browse when the owner allows it, under the guests' content rules.

- **Accounts' pages.** Signed in, the page lists four things in the same
  grid: every post, the home feed (new posts of followed searches, marked
  new since the last look), favourites, or a collection. A user page and
  the collections sit over the grid; the settings page gains the account
  (avatar, shrunk to 256 px in the browser before it is sent, the text
  about oneself, blacklist, followed searches, password). Tags have a
  right-click menu: search, follow, blacklist, copy. Pictures have one too,
  with "copy image" (also Ctrl+C), open in a new tab and save.
- **Guessing is slowed** (`guard.rs`): wrong passwords are counted in
  memory per address and name (five, then a wait doubling from thirty
  seconds to a quarter of an hour), per address (thirty) and per name
  (fifty, a short wait); sign-ups ten an hour per address, and at most 200
  accounts waiting for approval. The address is the peer's, or the one a
  trusted proxy forwards.
- **A forgotten password** (no mail is sent, so nothing to configure): an
  account makes itself a recovery code in the booru's settings (twenty
  random characters, shown once, kept as a SHA-256; making one asks for
  the password). `POST /auth/recover` takes the name, the code and a new
  password, ends the account's sessions and answers with the code that
  replaces the used one; wrong codes are counted like wrong passwords.
  Without a code, an admin sets a new password from the accounts page.
- **Games and stories** (Nexus and Vellum) are posts too, in the desktop
  app's Booru view and on the web page, which follows its look. `GET /api/post`
  takes `kind=art|all|stories|games` (art when left out, so older apps
  see what they did). A game's post id is `0x8000_0000 | id`, a story's
  `0xC000_0000 | id` (ids up to `0x3FFF_FFFF`), so favourites, votes,
  views and collections (roaring bitmaps of `u32`) hold them unchanged.
  They follow the art's visibility rules: a hidden tag, the guests' rules
  and a user's blocked tags hide them; searches, blacklists, follows and
  surprise order take them in (`hyrust-library/src/booru_items.rs`,
  `hyrust-api/src/hybooru_items.rs`). Sorted by import time they merge
  into the files by when they were added; other sorts list them after the
  files. Such a post carries `item` (kind, id, title, by, site, cover,
  words, chapters, summary) and no file; its own page adds description,
  screenshots, engine and version, or chapter titles, rating and date.
  A game's pictures come from `GET /api/item-image/{name}`, only a cover,
  banner or screenshot of a game the caller may see. The app draws a
  story (and a game with no cover) as a title card in a colour of its
  own, veiled to its mark in stream mode. Opened, a game has its banner,
  cover, description and gallery (and Play, in the app, for someone the
  library lets in), and a story is read where it is, a chapter at a time
  from `GET /api/story/{post}/chapters/{n}` (from 0; `{title, html}`, under
  the post's own visibility) with its author's picture from
  `GET /api/story/{post}/author-image`. "open in Vellum" / "open in Nexus"
  lead to where each is changed.
- **Live updates.** `GET /api/events` is the event stream in a booru's view:
  which visible posts were added, changed or purged, and a bare `resync` for
  broader changes; pages, jobs and notices are never sent. The page re-reads
  only what it shows, stream mode first, so a new tag that should blur or
  hide a post does so at once.
- **Stream mode** blurs or hides posts matching lists of searches in e621's
  syntax, so the booru can be shown on a stream. At the top of a line each
  item counts on its own; inside `( … )` e621's rules hold (every plain
  item, any `~` item, no `-` item).
  In the desktop app the files, the booru, Nexus and Vellum each keep their
  own switches and lists; games are matched by their tags, stories by their
  tags and rating. Until an answer is in, everything counts as caught.
- **Search builder:** Blockly with its Scratch-style renderer, vendored in
  `apps/booru/vendor/` and served gzipped, loaded only when the settings
  open. Pieces snap together into a line of the same syntax, and a plain
  English sentence says what the line catches.

## The web app

Vite, React and TypeScript, served by the daemon (`--web-dir`). It is a
management interface in Hydrus's layout: pages as tabs, each with its
search, thumbnail grid (virtualised, thumbnails fetched in packs of up to
200), tag list and preview. Other pages cover subscriptions, downloads,
jobs, duplicates, keys and agents, accounts, network settings and library
statistics. Queries refresh from the event stream; the app keeps one client
per connection and only catches up on a reconnection. Stream mode's lists
are matched by the daemon in one request (`POST /files/match`).

Controls share one stylesheet (`controls.css`): buttons, fields and
dropdowns are pills of one height so mixed rows line up, and dropdowns and
sliders are drawn by the stylesheet rather than the browser.

## Downloaders, subscriptions and the network

- **Hydrus downloader objects.** `hyrust-downloader` decodes Hydrus's
  serialised URL classes, gallery URL generators and page parsers (HTML and
  JSON formulae, string processing, content parsers) and interprets them
  with Hydrus's semantics, including the upgrade of older object versions.
  Imported definitions are kept and replayed on start.
- **Built-in sites** written for the current APIs: the e621 family (e621,
  e926, e6ai), rule34.xxx, Fur Affinity, pixiv, FANBOX, Bluesky and X.
- **Jobs** import URLs, paths or gallery searches with per-item progress,
  logs and pause, resume and cancel.
- **Subscriptions** are collections of queries with a downloader, route,
  timing, limits and tags. Checks are scheduled from each query's posting
  rate, and a run's files open as a page (`system:job=<id>`).
- **Routes:** downloads leave through named routes (an HTTP or SOCKS proxy
  and the domains it serves), chosen per job, per domain or by default, so a
  VPN container's proxy can carry chosen sites. Cookies (sent by the
  companion extension), per-domain headers and an optional FlareSolverr for
  Cloudflare challenges live in the network settings.
- **Bandwidth rules** pace requests: a gap and concurrency per host (1.5 s
  and one at a time by default), requests per five minutes, hour and day
  and bytes per day per domain, bytes per day overall, and requests and
  bytes per day per subscription, kept across restarts. Built-in limits
  give e621's file host, pixiv and fanbox slower paces. A 429 starts a
  per-host cooldown (Retry-After, or a minute doubling per repeat) that
  every request to the host sits out. A job whose first source is on
  pixiv.net, pximg.net or fanbox.cc runs a preflight: the exit country of
  the route it would use (`Fetcher::exit_of`, cached ten minutes, lookup
  url in `[network] geo_lookup_url`) must be JP and a FlareSolverr url
  must be set. Otherwise the job fails before any request, its
  subscription is paused, and a notice keyed `site-setup:<site>` is
  raised, which the web app shows as a dialog of instructions. A lookup
  that fails does not stop the job.

## Duplicates

Perceptual-hash pairs within a distance become potential pairs. A decision
settles a pair as the same file (groups merge under a king, optionally
copying tags and URLs and trashing the other copy), alternates or a false
positive. A filter page walks pending pairs nearest first, with a tag
comparison and bulk settling.

## Hydrus migration

`hyrust migrate-hydrus <dir> [--client-files <client_files> --adopt]` reads a
checkpointed copy of `client.db`, `client.master.db` and `client.mappings.db`
(never the live databases). With `--adopt` the library points at the
existing `client_files`, so nothing is copied. It imports files and
metadata, current, deleted, pending and petitioned mappings, siblings and
parents, URLs, notes, ratings, inbox state, import and modified times,
perceptual hashes, duplicate relationships, downloader definitions and
subscriptions with their seen-URL logs. The report is numbers only.

`--update` brings a migrated library up to date while Hydrus is still the
master copy. Because Hydrus wins (edits made in Hyrust since the last sync
are undone), it refuses to run without `--hydrus-wins` and copies the store
aside first. Once you work in Hyrust, it is not the tool to use.

## Agents (MCP)

`hyrust-mcp` is a stdio MCP server that runs on the agent's machine and
proxies to the daemon with one access key, whose permissions are the agent's:
the server hides tools the key cannot use and the daemon rejects anything
else. Thumbnails and images come back as MCP image content.

```json
{ "mcpServers": { "hyrust": { "command": "hyrust-mcp",
    "args": ["--server", "http://your-server:8787", "--key", "<key>"] } } }
```

## Desktop app and releases

`hyrust-desktop` runs `hyrustd` as a child with `--control-stdin` (one
command per line: stop or start the booru or Hyrust, status, quit; a closed
stdin quits, so the daemon never outlives the tray app). The tray menu opens
the management app or the booru and stops either or both. By default
everything stays on 127.0.0.1 without sign-in. The tray uses `tray-icon` on
all three systems (its pure-Rust `ksni` backend on Linux).

On Windows the pages open in the app's own windows (`window.rs`): a Win32
window per page filled by a WebView2 child, driven by the message pump the
tray already has, with what the pages remember kept in `webview` in the
data folder. The page is the web app itself, so there is one interface to
keep, and it looks the same as in a browser. With `server = "http://…"` in
`desktop.toml` (or `--server` once) nothing is started locally: the tray
and its windows show a Hyrust that runs elsewhere.

Stopping a listener gives open requests three seconds and then closes what
is left: a browser tab's event stream never ends by itself, and graceful
shutdown alone would wait for it.

### Choosing the library and importing from Hydrus

A library is opened once at start, so the daemon never swaps it while
running. The welcome screen (shown for a new, empty library) and Settings >
library use `/setup`:

- **A folder browser** over the daemon's own machine (`/setup/folders`),
  starting from the drives on Windows or `/`, the home folder and the
  removable-drive mount points elsewhere. Each folder is marked when it holds
  a Hydrus database (`client.db`, `client.master.db`, `client.mappings.db`)
  or a Hyrust library (`hyrust.redb`). The browser's own file picker cannot
  name a folder on the daemon's machine, and the daemon may be a NAS.
- **A look at a Hydrus folder** (`/setup/hydrus`), reading `client.db` only:
  how many local files, whether Hydrus is running, and where the media is.
  A write-ahead log with frames stops the import; a `client_running` file
  alone is only a warning, because Hydrus leaves it behind when it crashes.
  `client_files_subfolders` (newer Hydrus) or `client_files_locations`
  (older) say where each `fNN`/`tNN` prefix lives, relative to the database
  folder when inside it. Files or thumbnails spread over several folders are
  refused with the Hydrus menu item that gathers them.
- **The import** (`/setup/import-hydrus`) makes a new library at the chosen
  root: `hyrust.toml` points `files_root` and `thumbs_root` at Hydrus's
  folders, then `hyrust-migrate` fills the store. The import is a move away
  from Hydrus, not a way to run both: subscriptions carry on as they were
  there (paused ones stay paused), and Hydrus is not meant to be run on
  those files again. It
  runs on its own thread; progress lines and the counts report are polled.
  A failed import takes back the files it made, so the folder can be tried
  again. The target is always a folder without a library: never the open
  store, and never the Hydrus folder itself.
- **Switching** (`/setup/open`, and the end of an import): under the desktop
  app the daemon prints `library <path>`; the app saves it in `desktop.toml`
  and restarts the daemon there, and the web app reloads when `/setup`
  reports the new root. A server's owner restarts `hyrustd --root` by hand.
- **Paths that survive a move.** A files folder on the library's own drive
  is written to `hyrust.toml` relative to the library (`../client_files`),
  so a drive that comes up under another letter, or on another computer,
  still works. The desktop app looks for a missing library at the same path
  on the other drive letters and follows it when exactly one has it.
  `/setup/files` points the library at another files folder (files moved,
  or an empty folder after a loss).
- **Settings that are not the library's.** `hyrust.toml` also holds the
  daemon's tables (`[network]`); saving the library's keys rewrites only
  those keys and keeps the rest.
- **A first key.** When the desktop app is set to be reachable from other
  devices, a library it switches to may have no access key; it starts the
  daemon with `--create-key-if-none`, and the key is added to
  `admin-key.txt` under the library's path.

### Backups and recovery

The database is the part of a library that cannot be made again, so it is
copied to a folder of the owner's choice (`[backup]` in `hyrust.toml`:
`dir`, `every_hours`, `keep`). The media is not copied: it is large, and
what the database knows of each file (its hash and the urls it came from)
is enough to get most of it back.

- **Making one.** redb locks its file, and on Windows a lock keeps every
  other handle from reading it, so the store opens the database through a
  backend it shares with redb (`hyrust-store/src/backend.rs`) and reads the
  file through that, holding a write transaction so no commit lands in the
  middle. The copy is a database as a power cut would leave it, which redb
  recovers on open. It is written as `hyrust-backup-<date>-<time>.redb`
  (UTC) with the library's settings beside it, files folders in full, and
  all but the newest `keep` are removed. The daemon checks every five
  minutes and makes one when the newest is older than `every_hours`; a
  failure is a notice, once.
- **Restoring** (`/setup/restore`) makes a library in a new folder from a
  backup, never over an existing library, then switches to it. The files
  folders the backup names are used when they are still there.
- **Lost files** (`/recover/scan`, `/recover/missing`): the scan reads the
  256 file folders once and lists the files of my files and the trash that
  are not on disk. A `recover_files` job takes one file per item and tries
  its urls, a file's own address before a post page (whose parser names the
  file), through the same fetcher and pacing as any download. Only bytes
  whose SHA-256 is the file's own are written back, so a site that now
  serves a re-encoded picture never puts a near copy in the file's place.
  Files without a url are counted and left.
- **Files the database does not know** (`/recover/unknown`), as after
  restoring a backup older than they are: an ordinary path import where
  they lie.

### Requests from other sites' pages

The API answers any origin (extensions and tools call it), which is safe
while every request needs a key. With `--no-auth` (the desktop default, on
loopback) each request is the owner's, so a page on another site could use
the API through the owner's browser. In that mode a request that names an
`Origin` is refused unless the origin is this computer (any port), the
address the request was sent to (`Host`, or `X-Forwarded-Host` behind a
proxy), a browser extension, or one given with `--allow-origin`.

The desktop app never starts a library away from the default folder that
has no `hyrust.redb` (an external drive not plugged in): `--init` would make
an empty library in its place. It says so instead and offers to try again
or to use the default library.

`.github/workflows/release.yml` builds on version tags: a Windows installer
and zip, a macOS dmg (arm64 and x86_64 merged), a Linux desktop archive and
a static Linux server archive.

## Deployment

A static musl build runs on any Linux host, and the `Dockerfile` builds a
container (the web app in a Node stage, the binaries on Alpine, `tini` as PID
1). The daemon reads `HYRUST_ROOT`, `HYRUST_BIND`, `HYRUST_WEB_DIR` and
`HYRUST_JOB_WORKERS`; `--init` creates a library and `HYRUST_CREATE_KEY` (or
`--create-key`) prints the first access key once.

- **Run it as its own user.** It never needs root; the image runs as uid
  10001. A library that adopted Hydrus's `client_files` needs write access to
  the store's folders, not ownership of the files.
- **HTTPS.** Keys and session tokens travel in headers, so anything beyond a
  trusted LAN or an encrypted overlay such as Tailscale needs TLS:
  `--tls-cert`/`--tls-key` for a real certificate, or `--tls` for a
  self-signed one whose fingerprint the CLI and MCP server can pin. The
  daemon warns whenever it serves plain HTTP beyond localhost.

## Test data

Every fixture in the repository is synthetic or public: made-up libraries
built by scripts (`hyrust-migrate/tests/fixtures/make.py`), saved responses
from public e926, Bluesky and X posts, and Hydrus's stock e621 downloader
objects (`hyrust-downloader/fixtures/hydrus_defaults.py`).

## Dependency policy

Every new dependency is vetted before it is added, and the result is recorded
here. The checks: download the exact published source from crates.io (not the
GitHub repo, which can differ), look for `build.rs` and proc macros, grep for
process spawning, networking, filesystem writes, environment reads, dynamic
loading, inline assembly and embedded blobs outside tests, count `unsafe`,
confirm `forbid(unsafe_code)` where claimed, and check the crate owner,
repository age and download history. Nothing may compile C.

Pinning rule: a crate younger than six months or with a single owner is pinned
to an exact version (`=x.y.z`) so `cargo update` cannot pull an unreviewed
release. Cargo.lock checksums protect the pinned version from tampering.

### The egui app's video player

The egui app (`hyrust-app`, the released desktop app) plays video and audio itself,
behind its `video` feature (off by default, so the workspace builds
without any of this).

- **FFmpeg is linked here, and only here.** The rule below ("ffmpeg is a
  runtime binary, never linked") still holds for the daemon and the
  command-line tools; the desktop app is the exception, because a player
  needs the decoders in its own process. It links FFmpeg's **LGPL shared
  build** (FFmpeg-Builds, `ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip`,
  checked against the release's `checksums.sha256`), unpacked to the
  folder `FFMPEG_DIR` names (`third_party/ffmpeg`, not in the
  repository). Linking is dynamic: `avcodec`, `avformat`, `avutil`,
  `swresample` and `swscale` DLLs (about 125 MB) ship beside the program
  with FFmpeg's `LICENSE.txt`, which is what the LGPL asks of a program
  under another licence. A GPL build must not be put there: it would make
  the shipped app GPL.
- `ffmpeg-next =9.1.0` with `ffmpeg-sys-next 9.1.1` (zmwangx; about 10
  million downloads each; the usual Rust bindings). The `-sys` crate has a
  build script: with `FFMPEG_DIR` set it compiles nothing of FFmpeg, runs
  `bindgen` over the headers (which needs libclang, so LLVM on the build
  machine) and compiles one small C program with the system compiler to
  read version macros. Its `build` feature, which would clone and build
  FFmpeg, is off. Only the `codec`, `format`, `software-resampling` and
  `software-scaling` features are on. Pinned.
- `cpal 0.18` (RustAudio; 33 million downloads): the sound output. On
  Windows it talks to WASAPI through the `windows` crate eframe already
  brings; no C.
- Build machine only: a C compiler (MSVC Build Tools) and LLVM. A machine
  that runs the built app needs neither.

### Nexus archives (the egui app's installs)

`hyrust-app` unpacks a game's archive into its install folder and packs its
save files, nothing else, on uninstall; installing again puts them back. Audited
2026-12-12 from the published crates.io source:

- `zip =9.9.0` (zip-rs org, owners Plecra and Pr0methean; 390 million
  downloads, since 2014). Default features off; only `deflate-flate2`
  (miniz_oxide, already in the tree), `deflate64` and `lzma`. No build
  script. The only process spawn (`cmd.exe mklink`) is inside its
  `mod tests`; the `include_bytes!` are test data. 105 `unsafe`, mostly in
  the CRC and buffer code. Pinned (a major release every few months).
  Since 2026-12-15 also in `hyrust-vellum` (the server, NAS included), to
  read EPUB, DOCX and ODT story files: there with `deflate-flate2` only,
  so pure Rust (miniz_oxide), no new crates in the lock file. Its
  `scraper`, `ego-tree`, `regex`, `html-escape` and `flate2` were all
  already vetted (see below).
- `sevenz-rust2 =0.28.0` (hasenbanck; 3 million downloads; first published
  2025-02). Single owner, under a year old: pinned. Default features off,
  `util` only (no AES, no encoder). No build script, 3 `unsafe`, no
  networking or processes.
- `lzma-rust2 0.25.1 / 0.26.1` (hasenbanck, 41 million downloads), through
  zip and sevenz-rust2. `forbid(unsafe_code)` unless its `optimization`
  feature is on; sevenz-rust2 turns it on, which adds a bounded x86-64 /
  aarch64 `asm!` range decoder (`range_dec.rs`, read-only, `nostack`).
  Noted; protected by the lock file's checksum.
- `deflate64 0.1` (anatawa12, NobodyXu; 78 million), `typed-path 0.13`
  (chipsenkbeil; 105 million), `widestring 1` (VoidStarKat; 141 million):
  small, pure Rust, no build scripts. Noted.
- `unrar =0.5.8` with `unrar_sys 0.5.8` (muja; 0.9 million downloads, since
  2015). **This compiles C++**: RARLAB's UnRAR source, vendored in
  `unrar_sys/vendor/unrar`, built by `cc` with the build machine's MSVC.
  Allowed because it is the desktop app only (users need no compiler; the
  NAS crates stay pure Rust). Its build script only lists the `.cpp` files
  and links `powrprof` and `shell32`. The C++ was grepped for networking,
  process creation, `system`/`popen` and library loading: the only
  `LoadLibrary` is `LoadSysLibrary`, which loads `Crypt32.dll` from System32
  by full path; `getenv` reads `RAR` (command-line switches, not used by
  the DLL interface) and `HOME`. UnRAR's licence allows any use except
  building a RAR compressor. Single owner: pinned. `nix` and `winapi` come
  with it (`nix` only on Unix).
- Unpacking never runs anything from an archive, rejects names that leave
  the install folder (`..`, absolute paths, drive letters) and stops at a
  size and file-count limit.

### Game translation (`hyrust-localize`, 2026-12-16)

Nexus's Translate button (desktop app only) reads an RPG Maker MV or MZ
game's text with where each line is, who says it and which branch it is
on; asks the local Ollama (default `qwen3-vl:8b-instruct`, a Nexus
setting) first for a scene-by-scene cast and context index, then for the
translation in batches, as JSON held to a schema; checks each line (control
codes kept, choices one line) and writes a separate playable copy,
`<game folder> (English)`, beside the game. A line that fails its checks
twice keeps its Japanese and goes in the report. Work is cached in
`%APPDATA%\Hyrust\translate\<game id>` (`context.json`, `cast.json`,
`translations.json`, `report.json`/`.txt`), so a stopped run carries on and
a cast entry corrected by hand (`"fixed": true`) re-translates only its
scenes.

Games packed into their program are read too: a zip appended to nw.js
(the copy gets nw.js alone and the files beside it) and Enigma Virtual
Box (own reader after `evbunpack`'s layout, own aPLib depacker; the copy
holds the translated files but cannot be played yet, since the packed
program still shows its own files). RPG Maker XP/VX/VX Ace are not read.

Speed (2026-12-16): a translation starts its own `ollama serve` on a free
local port with `OLLAMA_NUM_PARALLEL`, flash attention and an 8-bit cache
(`ollama::Own`), with 3 requests side by side, or fewer until Ollama
reports the model wholly on the graphics card (`/api/ps` `size_vram` =
`size`); both passes' requests are then worked on by that many threads
(`Settings::workers`). The person's own Ollama and its settings are not
touched; when its own server cannot start or does not see the model, the
run uses the person's Ollama one request at a time. The server and its
model runner are in a Windows job object, so they end with the run or the
app. One request holds 8,192 tokens; `ollama::ask` gives the answer only
the room the question leaves. Measured on an RTX 4070 SUPER: 3 side by
side 2.7x one at a time; 4 and 6 give no more.

Less to ask: an exact copy of a scene is read once in the context pass,
and small scenes of one file share a request (up to 40 lines, every line's
row required by the schema's `minItems`; on made-up scenes with known
speakers this was also more accurate, 33 to 34 of 36 against 25 to 28 a
scene at a time). Lines that repeat share one translation (`groups`) when
their whole scene is a copy, or the same speaker says the same words to
the same person about the same person, or the line before is the same too;
names, descriptions, menu words and choices go by their words alone. The
database is translated first and its names are fixed terms in the
dialogue. A request carries only the cast and terms its lines name.
An answer
cut off or looping is asked again in halves (Ollama's "token repeat
limit" first again with temperature 0.6, repeat penalty 1.2); a re-run
asks again for every line that kept its Japanese or has Japanese left.
"Start over" (`job::start_over`) moves the kept work into a
`before-<time>` folder beside it, so everything is asked for again; cast
entries a person corrected (`fixed`) carry over, and the translated copy
stays until the new one is written.

No new crates: serde, serde_json, reqwest (blocking, to 127.0.0.1:11434),
regex, sha2, and `zip` with `deflate-flate2` plus flate2's pure-Rust
backend as in `hyrust-vellum`. `hyrust-app` gains windows-sys features
`Win32_System_Diagnostics_ToolHelp`, `Win32_System_Threading` and
`Win32_UI_Shell` (same crate and version) to warn when a game not started
from Nexus is running (a program under the games folder or a Steam, Epic,
GOG or Xbox games folder, or a full-screen Direct3D program).
`hyrust-localize` asks for the same `windows-sys 0.61` (Windows only) with
`Win32_Foundation`, `Win32_System_JobObjects` and `Win32_System_Threading`
for its server's job object.

### The egui app's credential store

- `hyrust-app` asks for `windows-sys 0.61` directly (Windows only), with
  the `Win32_Security_Credentials` feature: the Credential Manager calls
  for `src/vault.rs`. Not a new crate: the same one and the same version
  `hyrust-connect` uses and eframe already pulls in. Bindings only, no
  build script that compiles anything.

### The egui app's clipboard

- `arboard` 3.7.0 (1Password, MIT or Apache-2.0) puts a copied picture on the
  clipboard. egui itself copies text through it, so it was already in the lock
  at this version; only its `image-data` feature is asked for by name.

### TypeScript bindings and web app

- `ts-rs 12` (Aleph-Alpha/NyxCode, 26 million downloads, since 2020). Derives
  behind the `ts` feature of `hyrust-core` and `hyrust-api-types`, so normal
  builds never pull it. Mainstream; noted.
- npm: `react`, `react-dom`, `@tanstack/react-query`, `@tanstack/react-virtual`,
  `vite`, `@vitejs/plugin-react`, `typescript`. All first-party or top-tier
  ecosystem packages; `npm audit` clean at install. No UI framework.

### HTTP dependencies

- `axum 0.8`, `axum-extra 0.10`, `tower 0.5`, `tower-http 0.6`, `tokio 1`,
  `serde_json 1` (tokio-rs, tower-rs, serde-rs). Mainstream; noted.
  `tower-http`'s `compression-gzip` feature adds no crates beyond
  `async-compression` and `flate2` (pure-Rust `miniz_oxide`), already in the
  tree through `reqwest`.
- `reqwest 0.13` (seanmonstar, 978 million downloads). Mainstream; noted.
  Built with `default-features = false`; TLS comes from rustls below.

### Downloader interpreter (`hyrust-downloader`)

- `scraper 0.29` with `html5ever`, `selectors`, `cssparser`, `ego-tree`,
  `string_cache` (build-time codegen, pure Rust), `tendril`, `web_atoms`
  (build.rs writes generated atoms): the Servo HTML stack, 39 million and
  100+ million downloads. The audit greps hit `std::process::abort` in
  `servo_arc` and the codegen's file writes; nothing else. Mainstream; noted.
- `regex 1`, `base64 0.22`, `percent-encoding 2`, `html-escape 0.2`, `url 2`:
  mainstream; noted.

### TLS and the fetcher (`hyrust-net`)

Every TLS option that compiles C (`aws-lc-rs`, `ring`, OpenSSL, schannel
bindings via `native-tls`) is out. The stack is `reqwest` with
`rustls-no-provider` + `rustls 0.23` without default features +
`rustls-rustcrypto` (the RustCrypto organisation's provider, pure Rust) +
`webpki-roots` (Mozilla roots).

- `rustls-rustcrypto =0.1.0-pre.0` (RustCrypto org, owner tarcieri, 440k
  downloads, 17 files, 1 unsafe, no flags). Pre-release, so pinned exactly.
- `rustls 0.23` (build.rs only checks the compiler version), `rustls-webpki`,
  `rustls-pki-types`, `webpki-roots`, `rustls-platform-verifier` (platform
  APIs; on Linux `rustls-native-certs`, on Windows `windows-sys`),
  `hyper-rustls`, `tokio-rustls`: all rustls org. Mainstream; noted.
- RustCrypto primitives (`aes`, `aes-gcm`, `chacha20poly1305`, `p256`,
  `p384`, `rsa`, `ecdsa`, `ed25519-dalek`, `x25519-dalek`, `curve25519-dalek`,
  `sha2`, `hmac`, `hkdf`, `der`, `pkcs8`, `crypto-bigint`, `subtle`,
  `zeroize`, `cmov`). Mainstream; noted.
- `cookie 0.18`, `cookie_store 0.22`, `publicsuffix`, `psl-types`: cookie
  jar. Mainstream; noted.
- `ring 0.17` appears in the lock only through the Android and iOS branches
  of `rustls-platform-verifier`; `cargo tree -i ring` is empty for the
  desktop and musl targets, so it is never compiled.
- `memmap2 0.9` (memory-mapped reads for the SQLite reader) and `toml`
  (library config): mainstream; noted.

### MCP server (`hyrust-mcp`)

No new third-party crates: hand-written JSON-RPC over stdio on `serde_json`,
`clap`, `base64` and `hyrust-client`. The official `rmcp` SDK was skipped: it
pulls tokio, a schema generator and a transport stack for a line-delimited
loop.

### Events and pages

`futures-util 0.3` (default features off, for `stream::unfold` and `chain`)
and `tokio`'s `sync` feature in `hyrust-library` for the broadcast channel.
Both already in the tree.

### WebP encoders and ffmpeg

- `webp-lossy 0.1.0` (MIT OR Apache-2.0). 286 KB, no build script, no proc
  macro, no dependencies except optional `image-webp`. Zero `unsafe`,
  `forbid(unsafe_code)`, no I/O of any kind. Ships a clean-room provenance
  document. Concerns: very new, one maintainer, few downloads; a maintenance
  risk, not a malware risk. **Accepted, pinned to `=0.1.0`, default encoder.**
- `zenwebp 0.4.6` (AGPL-3.0 or commercial; Imazen) with helper crates from
  the same team. No build scripts; `unsafe` confined to the SIMD layers; the
  codec itself is `forbid(unsafe_code)`. **Accepted as the opt-in `zenwebp`
  feature. Enabling it makes the binary AGPL.**
- ffmpeg is a runtime binary, never linked. Recommended: a static LGPL build
  from FFmpeg-Builds (github.com/FFmpeg-Builds/FFmpeg-Builds), checked
  against the release's `checksums.sha256`; in the container image, Alpine's
  own `ffmpeg` package.

### Security scanning

Tools run in throwaway containers; none is a build dependency.

- SonarQube Community: analyses the web app, the Dockerfile and YAML, and
  scans every tracked file for secrets.
- `cargo-audit` (RustSec) checks Cargo.lock against the RustSec advisory
  database.
- `cargo clippy` with security-oriented restriction lints on non-test code
  (`string_slice`, `unwrap_used`, `expect_used`, `panic`,
  `indexing_slicing`, `cast_possible_truncation`, `arithmetic_side_effects`,
  `undocumented_unsafe_blocks`).

Results at the last audit: no known vulnerability in the locked crates and no
secrets. Fixes it led to: hex decoders that sliced strings by byte offset now
work on bytes; `postcard` builds without default features, dropping
`heapless 0.7`; `chrono` (unmaintained) was replaced by `jiff`. Open:
`paste` (unmaintained, compile-time only inside `rustls-rustcrypto`).

### jiff replaces chrono

- `jiff =1.0.3` (Andrew Gallant / BurntSushi; 332 million downloads). Features
  `std`, `tz-system`, `tzdb-zoneinfo`, `tzdb-bundle-platform` only. Pinned:
  single owner. No build script, no proc macro of its own; environment reads
  are `TZ`, `TZDIR` and its debug switches. **Accepted.**
- Brought along, same owner: `jiff-core`, `jiff-tzdb`, `jiff-tzdb-platform`,
  `jiff-static`; plus `portable-atomic-util` (taiki-e). Net effect: six crates
  in, ten out, including one with a C build script.

### HTTPS

- `x509-cert 0.3` (RustCrypto formats team; 72 million downloads) with the
  `builder` and `pem` features, to make the self-signed certificate. No build
  script, no proc macro, `forbid(unsafe_code)`. **Accepted.**
- Brought along: `der_derive 0.8` (same team) and `flagset 0.4` (Enarx).

### Server proof (2026-12-15)

No new crates. `hyrust-api-types` now uses the workspace `sha2` for the HMAC
the server proves itself with (`hmac_sha256`, checked against RFC 4231's
test vectors). `hyrust-client` uses `getrandom 0.4` for the nonce: the same
version `hyrust-api` already uses.

### Blockly for the booru's search builder

- `blockly@13.5.0` and `@blockly/block-dynamic-connection@13.5.0` (npm),
  Apache-2.0, maintained by the Raspberry Pi Foundation. Tarballs fetched
  from registry.npmjs.org, sha512 matched against the registry's
  `integrity`, and npm provenance checked: both built by
  `.github/workflows/publish.yml` on `main` of
  github.com/RaspberryPiFoundation/blockly. No install scripts.
- Vendored: `blockly_compressed.js`, `msg/en.js`, the plugin's
  `dist/index.js` and `media/` without the sounds. The core's one `fetch`
  loads sound files from the media path; Hyrust sets its own path and turns
  sounds off. **Accepted.** `flate2` serves them gzipped.
- The plugin's group blocks are used; its previewer is not. It adds a slot
  beside every filled slot a dragged piece passes, so a group grew under
  the pointer and the pieces moved away from where they were aimed. A group
  keeps its one empty slot instead: filled slots refuse a drop (a
  connection checker), and a piece let go anywhere on a group is put into
  the empty slot, the group glowing while the piece is over it.

### Desktop tray app

- `tray-icon =0.28.0` (tauri-apps) with `default-features = false`, plus
  `ksni` on Linux. Brings `muda` (tauri-apps menus), `crossbeam-channel`,
  `dpi`, `keyboard-types`, `windows-sys` on Windows, the `objc2` family on
  macOS, and on Linux `ksni` with `zbus`/`zvariant` and the smol async stack;
  55 crates in all. Build scripts only probe the compiler or set cfgs;
  network and process use is where each crate's job puts it. No C on any
  target. **Accepted.** Since 2026-12-09 the egui app (`hyrust-app`) uses
  the same crate, version and features on Windows and macOS for its tray
  icon while it hosts a server; nothing new in the lock file. Its Server
  page lists this computer's addresses through `GetAdaptersAddresses`:
  three more features of the `windows-sys` it already has
  (`Win32_NetworkManagement_IpHelper`, `..._Ndis`, `Win32_Networking_WinSock`),
  no new crate.
- `wry =0.58.2` (tauri-apps: the Tauri team's webview library, the one
  inside Tauri), Windows only, with `default-features = false`: the app's
  own windows are the system webview (WebView2) in a plain Win32 window
  this app makes itself, so no windowing library comes with it. Brings
  `webview2-com`, `webview2-com-sys` and `webview2-com-macros` 0.39.1
  (wravery/webview2-rs, the bindings Tauri uses), `windows` 0.62 and its
  family (Microsoft), `cookie`, `http`, `time`, `dunce`, `dpi`,
  `raw-window-handle`. Build scripts: `wry`'s only sets link flags for
  macOS and writes Android files when asked to; `webview2-com-sys`'s adds a
  link search path. No C is compiled. **One prebuilt binary is linked**:
  Microsoft's `WebView2LoaderStatic.lib`, shipped inside
  `webview2-com-sys`. Checked: its x64 loader files are byte for byte those
  of Microsoft's own NuGet package `Microsoft.Web.WebView2` 1.0.3800.47
  (SHA-256 of the static library `89c6b872…f25d8`), and the DLL beside it
  carries Microsoft's signature. Not used on Linux, where the system
  webview is GTK's (C): the browser is opened there. **Accepted.**

### Accounts

- `argon2 =0.6.0` (RustCrypto password-hashes), Argon2id with the crate's
  default (OWASP) parameters, stored as PHC strings. No build script, no
  network, process or environment access. **Accepted.** Brought along, all
  RustCrypto: `blake2`, `password-hash`, `phc`.

## Native API

Served by `hyrustd` under `/api/v1`. JSON everywhere except file content and
thumbnails. Authenticate with an access key in `Authorization: Bearer <key>`
(preferred), the `Hyrust-Access-Key` header, or `?access_key=`; accounts use
a session token in the same places or the `hyrust_session` cookie. Keys carry
any subset of Hydrus's fourteen Client API permissions, with the same numeric
ids. `hyrustd --no-auth` skips keys and is only accepted on a loopback bind.

The CLI has a remote mode: with `--server` (or `HYRUST_SERVER`) and `--key`,
every command except `init`, `migrate-hydrus` and `phash` runs against the
daemon, through the same `Backend` trait as local mode.

| Method and path | Permission | Purpose |
|---|---|---|
| GET `/version` | none | API and build version |
| GET `/verify` | any key | Name and permissions of the caller |
| GET `/services`, GET `/stats` | search | Services; library counts |
| GET `/search?q=..&q=..&sort=&order=&offset=&limit=&file_domain=&tag_domain=&seed=` | search | Bitmap search with sorting and paging, returns ids and summaries |
| POST `/search` | search | Same, JSON body. `ids_only=true` skips summaries |
| POST `/files/summaries` `{ids[]}` | search | Summaries for explicit ids in the order given (at most 10000) |
| POST `/files/match` `{lines[]}` | search | The files any of stream mode's lines catches, in my files and the trash |
| GET `/events` | search | Server-sent events: `hello {seq}`, then `files_added`, `files_changed {field}`, `files_purged`, `page_changed`, `page_deleted`, `job_changed`, `subscription_changed`, `network_changed`, `index_rebuilt`, ...; `resync` when a slow reader fell behind |
| GET `/pages`; GET, PUT, DELETE `/pages/{id}`; GET `/pages/{id}/files` | search / manage pages | Pages (tabs) and their files in their sort |
| POST `/files/arrange` `{ids[], anchor, place: newer\|older}` | edit file times | Move files next to the anchor in import-time order |
| GET `/stats/activity?days=` | search | Daily series, monthly growth, storage by kind |
| GET `/files/{id}`, GET `/files/by-hash/{sha256}` | search | Full detail: tags per service, urls, notes, ratings, domains, deletions, phashes, duplicate group |
| GET `/files/{id}/content` | search | The file, with HTTP range support |
| GET `/files/{id}/thumbnail` | search | Thumbnail, generated on first request if absent |
| GET `/files/thumbnails?ids=1,2,3` | search | Up to 200 thumbnails in one response (`u32 id, u16 mime length, mime, u32 length, bytes` per entry, little endian) |
| GET `/files/{id}/similar?distance=&limit=`; GET `/duplicates?distance=&limit=` | search | Perceptual-hash neighbours and pairs |
| POST `/files/tags` `{ids[], service?, add[], remove[]}`; POST `/files/{id}/tags` | edit file tags | Tag edits |
| POST `/files/tags-summary` `{ids[], service?, limit?}` | search | Tags of a set of files with per-file counts |
| POST `/files/archive`, `/files/inbox`, `/files/trash`, `/files/restore` `{ids[], reason?}` | import and delete files | Inbox and trash moves |
| POST `/files/purge` `{ids[], confirm: true}` | import and delete files | Delete trashed files from disk |
| POST `/files/discard` `{ids[], confirm: true}` | import and delete files | Remove files as if never imported. Their tags, ratings, notes and duplicate links stay for 30 days (brought back meanwhile, they have them still); the monthly upkeep then clears what is left (`discarded` table, setting `upkeep.last_ms`) |
| POST `/files/download-again` `{ids[]}` | import and delete files | Download files deleted for good again, from the urls kept for each; only the very same file is taken. Answers the job, and how many had no url or were not deleted |
| PUT `/import/deleted` `{enabled}` | import and delete files | Whether imports and downloads started from now on bring back files deleted for good. Off by default; never applies to subscriptions. `GET /stats` says how it stands (`deleted_let_in`) |
| POST `/import/paths`; POST `/import/upload` | import and delete files | Import files the daemon can see; upload one file. Only media is read from a path, at most 4 GB a file, never the system's own files, the library's own folder or `/` (`hyrust-library/src/import_guard.rs`) |
| POST `/import/web` `{page?, link?, images[], whole_page?, title?, tags?, find_original?}` | import and delete files | A browser's "send to Hyrust": a page or link a downloader knows is parsed (a listing only when the whole page was sent); otherwise the image urls are downloaded with the page as each file's source url and Referer. A post its downloader is refused falls back to the images sent (`seen_files`). With `find_original` (one image), the job first asks the lookup services (`hyrust-jobs/src/original.rs`), in order, which post holds the image: e621's own image search (`[network] e621_iqdb_url`, no key, empty to turn off; matches of 80% or more, deleted posts left out; ten seconds between searches, as a 429 would put every e621 download on hold), then, each only when its key is in the network settings, FuzzySearch (`[network] fuzzysearch_url`, header `x-api-key` for `api.fuzzysearch.net`; matches up to 5 hash bits apart, e621 first; one request in 5 s) then SauceNAO (`[network] saucenao_url`, query parameter `api_key` for `saucenao.com`, needs FlareSolverr; matches of 80% or more; one request in 8 s, 90 a day). The first match a post downloader takes (not the sending site; pixiv and fanbox last) is imported and no further service is asked; with none, what was sent is imported with the tag `source:<site>`, and the item's note says why after `no original:`. These are the only outside services asked about a file: each gets the image's address |
| GET `/tags/autocomplete?prefix=&service=&limit=` | search | Tags with counts |
| GET, PUT `/tags/rules?service=` | search / manage database | A tag service's siblings and parents |
| GET, POST `/access-keys`; DELETE `/access-keys/{key}` | manage database | Key administration |
| GET `/content-rules` | manage database | Tags hidden from guests, users, non-admins or keys |
| PUT `/content-rules`, PUT `/tagging-rules` | manage database, owner or admin | Change them (a bot key may not lift its own restrictions) |
| GET, PUT `/network`; POST `/network/cookies`; DELETE `/network/cookies/{domain}` | manage cookies and headers | Routes, default route, FlareSolverr, headers, cookies (values never returned) |
| POST `/network/routes/{name}/test`; POST `/network/solver/test` | manage cookies and headers | What the world sees from a route; FlareSolverr's version |
| POST `/rebuild-index` | manage database | Rebuild derived indexes |
| GET `/setup`; POST `/setup/welcomed` | manage database, owner or admin | Where the library and its files are, whether the welcome screen is due, an import's progress |
| GET `/setup/folders?path=`, `/setup/hydrus?path=` | manage database, owner or admin | Browse the daemon's folders; look at a Hydrus database before importing |
| POST `/setup/import-hydrus` `{db_dir, root}`; POST `/setup/open` `{root}` | manage database, owner or admin | Import a Hydrus database into a new library using its media in place; switch to (or make) a library |
| GET `/setup/backups?path=`; POST `/setup/restore` `{backup, root}` | manage database, owner or admin | The backups in a folder; make a library in a new folder from one and switch to it |
| POST `/setup/files` `{files_root, thumbs_root?}` | manage database, owner or admin | The library's files are in another folder now |
| GET, PUT `/backup` `{dir, every_hours, keep}`; POST `/backup/run` | manage database, owner or admin | Backup folder, interval and count, the backups there; make one now |
| POST `/recover/scan` | manage database + import | Count files missing from disk and files on disk the database does not know |
| POST `/recover/missing`; POST `/recover/unknown` | manage database + import | Queue a job that downloads lost files again from their urls; queue an import of the unknown files |
| GET, POST `/jobs`; GET, DELETE `/jobs/{id}`; GET `/jobs/{id}/items`, `/jobs/{id}/log`; POST `/jobs/{id}/pause`, `/resume`, `/cancel` | import and delete files | Background jobs (url, path and gallery imports) |
| GET `/downloaders`; POST `/downloaders/import` `{json}` | import and delete files / manage database | Downloader definitions; import Hydrus downloader objects |
| GET, POST `/subscriptions`; GET, PUT, DELETE `/subscriptions/{id}`; POST `/subscriptions/{id}/run`, `/pause`, `/resume` | import and delete files | Subscriptions |
| GET `/hybooru/api/post?query=&page=`, `/hybooru/api/post/{id}`, `/hybooru/api/tags?query=`, `/hybooru/api/ids?query=` | search | Hybooru-compatible subset: 72 posts a page, tags with underscores, `order:` in queries, an unpaged id search |
| GET `/hybooru/api/events` | search | The event stream in a booru's view |
| GET `/hybooru/files/f<sha256>.<ext>`, `/hybooru/files/t<sha256>.thumbnail` | search | A file (byte ranges) and its thumbnail, by hash |
| POST `/auth/login`, `/auth/signup`, `/auth/logout`; GET `/auth/config`, `/auth/me`; POST `/auth/password`, `/auth/claim-owner` | none / any | Accounts: sign in, sign up, sign out, who the caller is |
| GET, PUT `/accounts/settings` | moderator / admin | Guest browsing, sign-up modes, session length |
| GET, POST `/users`; PATCH, DELETE `/users/{id}`; POST `/users/{id}/approve`, `/reject`, `/transfer-ownership` | moderator+ (by rule) | Accounts and their roles |
| GET, POST `/invites`; DELETE `/invites/{code}` | admin | Invite codes with a use limit and an expiry |
| GET, PUT `/accounts/identity` | owner | Trusted proxy headers, OpenID Connect, sync sources |
| GET `/auth/oidc/start`, `/auth/oidc/callback` | none | Single sign-on through OpenID Connect |
| POST `/accounts/sync` | the source's registered key | Another service pushes accounts and roles |

Tag domain: omitted or `all` means every tag service at once ("all known
tags"), the default for search, autocomplete and the tag summary, as in
Hydrus. Writes need one service and default to "my tags".

Sort fields: `import_time` (default, descending), `size`, `width`, `height`,
`duration`, `frames`, `id`, `random` (stable per `seed`).
