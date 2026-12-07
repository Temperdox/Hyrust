# Hyrust

A ground-up rebuild of the Hydrus Network media manager in Rust, with a
headless server, a desktop app, a modern web UI, and a plugin system that
ships robust and experimental features side by side.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design and the
phased plan.

## Guide

[The Hyrust guide](docs/guide/index.html) walks through every page of the
app and the booru with numbered screenshots, and ends with a FAQ. It is a
static page under `docs/`, made for GitHub Pages (Settings → Pages →
branch `main`, folder `/docs`). `tools/guide/` rebuilds it: `harness.mjs`
takes the screenshots from a demo library and `build.py` writes the page
from `content.py`.

## Screenshots

The management app (`apps/web`): the archive, and a file opened in it.

![The archive page of the Hyrust app: search, tag list and a grid of files](docs/screenshots/hyrust-archive.jpg)

![A file opened in the Hyrust app](docs/screenshots/hyrust-viewer.jpg)

The built-in booru: posts, a post's page, and another theme with ambient
colour turned on.

![The booru's posts page, signed in](docs/screenshots/booru-grid.jpg)

![A post's page on the booru, with its tags](docs/screenshots/booru-post.jpg)

![The booru in the mocha theme with ambient colour on](docs/screenshots/booru-ambient.jpg)

The pictures in these screenshots are safe-rated posts from
[e926.net](https://e926.net), used as sample content; each belongs to its
artist, named on the post.

## Status

Phase 1 complete. The library core works from the command line:
content-addressed import with multi-hashing, WebP thumbnails and a
Hydrus-identical perceptual hash; namespaced tags with autocomplete; inbox,
archive and trash; bitmap-indexed search over tags and metadata; similar and
duplicate search. A Hydrus database migrates in seconds with every count verified,
subscriptions and downloader definitions included. `hyrustd`
serves the native HTTP API with Hydrus-style access keys and, with
`--web-dir`, the management UI in `apps/web`: pages as tabs, tag list with
counts, selectable grid, manage tags, inbox and trash on the selection,
import. Next: more of the client (duplicates, services, downloaders), then
the Tauri desktop shell.

## Crates

| Crate | Purpose |
|---|---|
| `hyrust-core` | Hashes, ids, tags, the Hydrus-compatible mime table, file store layout |
| `hyrust-store` | `redb` store: files, interned tags, services, inbox, trash and deletion records, perceptual hashes, append-only mappings log, derived roaring bitmaps and metadata indexes, index rebuild |
| `hyrust-index` | Search as bitmap algebra, FST tag index, query syntax, autocomplete |
| `hyrust-media` | One-pass SHA256/MD5/SHA1/BLAKE3, mime sniffing, header probing, WebP thumbnails (JPEG fallback, optional `zenwebp` feature), Hydrus-identical perceptual hash |
| `hyrust-sqlite` | Pure-Rust read-only SQLite file reader used by the migrator |
| `hyrust-migrate` | Hydrus client database importer with a counts-only verification report |
| `hyrust-library` | One API over store, index and media: import, search, details, thumbnails, file operations, access keys |
| `hyrust-api-types` | The API's request and response types, shared by server, Rust client and (later) TypeScript |
| `hyrust-api` | Native HTTP API (axum) with Hydrus-style permissions |
| `hyrust-client` | Blocking Rust client for the API |
| `hyrustd` | Headless daemon serving the API |
| `hyrust-connect` | Hyrust Connect: one window onto somebody else's Hyrust and booru, with saved connections (Windows) |
| `hyrust-cli` | The `hyrust` binary; runs against a local library or a daemon (`--server`) |

## Install

**On a desktop** (Windows, macOS, Linux), download from the releases page:

- Windows: `hyrust-<version>-windows-x64-setup.exe` (installs for you
  alone, no admin prompt; can start Hyrust when you sign in), or the zip.
- macOS: `hyrust-<version>-macos-universal.dmg`, drag Hyrust to
  Applications. It is not notarized: the first time, right-click it and
  choose Open.
- Linux: `hyrust-<version>-linux-x64-desktop.tar.gz`, unpack and run
  `./install-desktop.sh` (add `--autostart` to start at sign-in). The tray
  icon needs a desktop with StatusNotifierItem support (KDE, XFCE,
  Cinnamon, GNOME with the AppIndicator extension).

Starting Hyrust starts everything: the library, the management app and the
booru. It sits in the system tray (the menu bar on macOS); right-click
the icon to open Hyrust or the booru in your browser, stop or start the
booru or Hyrust on their own, or quit, which stops both. The library and
`desktop.toml` live in `%APPDATA%\Hyrust`, `~/Library/Application
Support/Hyrust` or `~/.local/share/hyrust`. By default everything stays on
this computer (127.0.0.1) and needs no sign-in; set `host = "0.0.0.0"` in
`desktop.toml` to reach it from your phone or other computers, and Hyrust
then asks for keys and accounts (the first admin key is written to
`admin-key.txt` beside it).

On Windows, Hyrust and the booru open in the app's own windows, not in a
browser tab (they are the same pages, shown by the webview that is part of
Windows; `window = false` in `desktop.toml` goes back to the browser). To
use the app for a Hyrust that runs somewhere else, such as a NAS, start it
once as `hyrust-desktop --server http://your-nas:8787` (add
`--booru http://your-nas:8872` if the booru is elsewhere): it remembers
that, starts nothing on this computer, and its tray menu opens that
server's Hyrust and booru, which ask for a sign-in themselves.
`--server none` goes back to a library on this computer.

### Hyrust Connect: an app for somebody else's Hyrust

`hyrust-connect.exe` (Windows; one file, nothing to install) is for a person
who uses a Hyrust that somebody else runs. It starts no library of its own.
It is one window: a bar along the top switches between **Hyrust** and the
**Booru** of the connection in use (each keeps its place while the other is
shown), and carries one button for every saved connection, so going to
another is one click. The **+** opens the connections page, where a
connection is added (a name, the Hyrust address as it would be typed into a
browser, and the booru's address if it is not the same computer on port
8872), changed or removed. The first time it opens there is only that page.
Each server asks for its own sign-in and the app remembers it. Connections
are kept in `%APPDATA%\Hyrust Connect\connections.toml`.

**Coming from Hydrus?** The first time Hyrust opens, it asks how to start:

1. Close Hydrus, for good: Hyrust takes its place rather than running
   beside it.
2. Choose **Move over from Hydrus**, then browse to Hydrus's database folder,
   the one holding `client.db` (on an external drive too; Hydrus folders
   are marked).
3. Choose where Hyrust keeps its own library: **beside the Hydrus
   database** (everything stays together on that drive) or **on this
   computer**.
4. Press **import**. Tags, inbox, ratings, notes, urls, duplicates,
   downloaders and subscriptions (as they were; paused ones stay paused)
   come along, and the counts are
   checked against Hydrus. Hyrust then restarts on the new library.

Your files are not copied: Hyrust uses Hydrus's media folder where it is,
as its own files folder from then on, so keep that folder even if you
uninstall Hydrus. Hydrus's database is only read and stays as it was, a
backup of the library as it was on the day you switched. If the library is on a
drive that is not plugged in when Hyrust starts, it says so and waits
rather than starting an empty library. **Settings > library** shows where
everything is, and imports or opens another library later. A drive that
comes up under another letter is found again by itself.

**Back up the database.** In **Settings > library**, choose a backup folder
(on another drive than the library), how often and how many to keep. A
backup holds everything Hyrust knows (tags, urls, ratings, subscriptions),
not the pictures and videos. With one:

- **The database is lost:** choose **Restore from a backup** on the welcome
  screen or in Settings. Your files are used where they are.
- **Files are lost:** **Settings > library > repair > check files** counts
  what is missing and downloads it again from the urls recorded for each
  file, at the sites' usual pace. Only a download that is exactly the lost
  file is kept; files without a url cannot come back this way.
- **The backup is older than some files:** the same check finds files on
  disk the database does not know and brings them in.

**On a server**, use `hyrust-<version>-linux-x64-server.tar.gz` (static
binaries, no tray) or the container below. Nothing starts by itself:
run `hyrustd` the way your system starts services. It serves the
management app and API on `--bind` (8787), the Hydrus-compatible API on
45869 and the booru on 8872 (`--no-booru` to leave it off):

```sh
hyrustd --root /srv/hyrust --init --bind 0.0.0.0:8787 --web-dir ./web --create-key admin
```

`--create-key` prints an admin key once; keep it. For example, as a
systemd service (adjust users and paths to taste):

```ini
[Unit]
Description=Hyrust
After=network-online.target

[Service]
User=hyrust
ExecStart=/opt/hyrust/hyrustd --root /srv/hyrust --bind 0.0.0.0:8787 --web-dir /opt/hyrust/web
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

## Try it

```sh
cargo build --release
export HYRUST_ROOT=~/hyrust-data        # or pass --root
hyrust init
hyrust import ~/Pictures -t "source:local"
hyrust search "source:*" "system:filetype=png"
hyrust search --count -tagname "system:width>=1920"
hyrust autocomplete sou
hyrust tag <sha256-or-id> "character:someone" "rating:safe"
hyrust info <sha256-or-id>
hyrust archive <ids...>            # or: inbox
hyrust trash <ids...> --reason "dupe"
hyrust restore <ids...>
hyrust purge <ids...> --yes       # deletes trashed files from disk
hyrust discard <ids...> --yes     # removes files as if never imported (test cleanup)
hyrust similar <id> --distance 4
hyrust duplicates --distance 2
hyrust phash some-image.png       # Hydrus-compatible perceptual hash
hyrust stats
hyrust rebuild-index

# import an existing Hydrus client (close Hydrus first, or use a backup);
# subscriptions and downloader definitions come along, subscriptions paused.
# --adopt uses Hydrus's media folders in place, found from its database
# (or given with --client-files)
hyrust init
hyrust migrate-hydrus /path/to/hydrus/db --adopt
hyrust migrate-hydrus /path/to/hydrus/db --client-files /path/to/client_files --update --hydrus-wins   # later, only while you still work in Hydrus

# serve the API
hyrust api-key create --name "my app"        # prints the key once
hyrustd --bind 127.0.0.1:8787                 # or --no-auth on loopback; --create-key NAME for a first key
curl -H "Authorization: Bearer <key>" "http://127.0.0.1:8787/api/v1/search?q=system:inbox&limit=5"

# web UI (needs Node): build once, then let hyrustd serve it
(cd apps/web && npm install && npm run build)
hyrustd --bind 0.0.0.0:8787 --web-dir apps/web/dist   # open http://host:8787

# regenerate the TypeScript bindings after changing hyrust-api-types
cargo test -p hyrust-api-types --features ts

# every command also works against a running daemon
export HYRUST_SERVER=http://nas:8787 HYRUST_KEY=<key>
hyrust search --count system:inbox
hyrust import ./new-pictures -t "source:phone"   # uploads; --server-paths imports paths the daemon can see
```

The endpoint list is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#native-api).

Search terms are ANDed. Prefix a term with `-` to exclude it. Because of
that, options such as `--count` and `--limit` go before the terms. `namespace:*`
matches a whole namespace, `*` works as a wildcard, and `system:` predicates
cover `inbox`, `archive`, `filetype=`, `size`, `width`, `height`, `duration`,
`frames`, `imported` (as an age, e.g. `system:imported<7d`), and `has audio`
or `no audio`.

## Source tags

Every download is tagged with the site it was read from: a file from e621
gets `source:e621`. The settings page has the switch, and can give the tag
to files already in the library that have no `source:` tag yet: it lists
how many there are per site and tags those of the sites you tick. Each
file counts for one site: the booru when it has a booru's address (the
other sites among its urls are the sources the booru names), otherwise
the site most of its urls are on. A site's file host is the site
(`twimg` and `twitter` are `x`).

## Network routes, cookies, FlareSolverr

The settings page (gear in the rail) holds network routes: named proxies
and the domains they serve, for example a "jp" route through a gluetun
container for pixiv. Jobs and subscriptions can pick a route. The same page
stores per-domain login cookies (pasted, or sent by the companion browser
extension for Firefox, Brave and Opera GX in `extension/`; each release
has its zips; the extension also adds "Send to Hyrust" to the right-click
menu of images, links and pages, and can have Hyrust look an image's
original up first, which sends the image's address to e621's image
search, and to FuzzySearch and SauceNAO if their keys are in the settings;
an image sent from a post on X that Hyrust has to take as the browser showed
it is tagged `creator:<name>` from the post's address, unless a lookup finds
the original, whose own tags are used),
per-domain headers and the FlareSolverr address.
Changes apply at once, no restart.

Downloads are paced to be a polite guest, slower than Hydrus: one request
at a time per site with 1.5 seconds between them, and no more than 100
requests in five minutes, 500 an hour and 2,500 a day to one site (pages
and files both count), 8 GB a day per site and 16 GB a day in all. A big
search therefore arrives in batches: a download that reaches a cap pauses
and carries on by itself, and a subscription leaves the rest for its next
check (each also gets 1,000 requests and 1 GB a day). e621 and e926 get
pages every 1.5 s and files every 3 s, inside their published limit;
pixiv and fanbox get 3 to 4.5 s and smaller caps (60, 300 and 1,500). A
site that answers "too many requests" is left alone for a minute, doubling
each time it repeats. All of it can be changed per site in settings. Usage over
the last day shows under the rate limits on the settings page.

pixiv and fanbox are only contacted when the connection comes out in Japan
and a FlareSolverr is set up. Before such a download Hyrust looks up where
it exits (ipinfo.io by default); if that is not Japan, or no FlareSolverr
address is set, nothing is sent to the site, the subscription is paused,
and the app opens a dialog with what to do: a VPN set to Japan, split
tunnelling for Hyrust, or a proxy route, and how to run FlareSolverr on
this computer or a server.

Built-in downloaders: the e621 family (e621, e926, e6ai), pixiv (artist
lookup by user id, tag search, artwork pages including multi-page manga;
ugoira animations are skipped for now), FANBOX (creator lookup; posts
with images and files), rule34.xxx (tag search; needs the account's API
key and user id as query parameters in the settings) and Fur Affinity
(artist and scraps lookup; needs FlareSolverr and, for adult work, the
account's cookies). pixiv and FANBOX need your browser's session cookie
for restricted or supporter-only works, and both are rate-limited by
default to a request every few seconds.

Subscriptions are collections: one per site, holding the things you
follow there. Name one, pick the site, type the first thing to follow,
and add more from the collection's follow line. Timing defaults to automatic,
Hydrus style: checked daily when a query finds a lot, monthly when it
finds little, dormant after three months of nothing new.

A collection can be sent to somebody: **export** on its row saves a file
with the site and what it follows there (and its limits and tags; nothing
of the library, no history, no network route). **import**, beside "new
collection", reads such a file. The file says which site it is for,
whatever it was named, so the import offers the collections already kept
for that site to add it to (only what is not followed yet is added, and
that collection's settings stay), or makes it a new collection, under the
name it came with or another, paused unless said otherwise.

Desktop VPN apps (Bitdefender, Proton, …) have no proxy: make a route with
an empty proxy and an expected exit country. Jobs on it go out through the
VPN and refuse to start when the exit is somewhere else.

## Notices

Anything that wants to tell you something (the daemon, an agent over MCP,
a plugin) posts a notice: a toast that lands in every open app and stays
in the bell's panel. The daemon keeps them, so a refresh or another device
shows the same panel, and reading or dismissing one is shared. Notices carry a little markup for colour and weight,
so a completed job reads with its name as a pill, "completed" in green and
the counts coloured by meaning.

## AI tags

Tags added by an MCP agent (or by any client that says `source: "ai"`)
are remembered as AI-applied and shown with an AI badge in the file
details and the duplicate tag compare.

## Status

The stats page's left column shows the daemon live: both APIs with their
request rates, open event streams and active keys, the downloader's
traffic, jobs and workers, and the store's size.

## Duplicates

The duplicates page walks the pairs the perceptual hashes suggest, one at
a time side by side: left or right is better (the other goes to the
trash after its tags and urls move over), same quality, alternates, or
not related, with one key per answer. A weighted verdict (resolution,
tags by hand, downloader tags, size, AI tags, age) recommends a side, and
"settle in bulk" applies the same verdict to every waiting pair under
rules you set: which factors count, how sure it must be, whether tags
(all, or all but an AI's), and urls move to the keeper, and whether the
loser is trashed. Preview first, then run. Hydrus's potential pairs and
alternates come across in the migration.

`d` (or the pill in the corner of either picture) marks in red where the
two pictures differ: each difference is marked on the picture that has
more there, so a caption, a watermark or an extra detail one copy has and
the other lacks stands out on the copy that has it. It is worked out in
the browser on small copies of the two. Calling a pair alternates never
moves tags or urls, whatever the merge toggle says.

## Low quality pictures

The button under duplicates on the rail opens a page of pictures that
hold little detail: small ones, and large ones that were blown up from
something small. A scan (started from the page; it reads every picture
once, on half the computer's cores, so a large library takes a while, and
it can be stopped and carried on later) estimates how much each picture was enlarged, from two signs:
pixels that repeat in runs (pixel doubling) and edges that are no longer
sharp anywhere (smooth enlargement). The page lists pictures whose detail
is worth less than a size you pick (a 4000 px picture enlarged four times
counts as 1000 px), or the enlarged ones alone. Under its bar it is an
ordinary files page, so tags narrow it and what is picked can be trashed.
The same lists are search terms anywhere: `system:detail<600` and
`system:enlarged>=2`.

It is an estimate. Strong enlargements (three times and up) are found
reliably; a mild smooth one (about twice) is often missed, and a picture
that is soft everywhere (fog, a blurred photo, a soft painting) can read
as enlarged. Only scanned files are listed; files added later are looked
at by the next scan.

## Large pictures open in steps

A still picture of 768 kB or more opens in steps, in the app's viewer and in
the booru's viewer and post page (not its slideshow): the thumbnail at once,
then a smaller copy (1600 pixels on its long side), then the picture itself,
each in the same place so nothing moves. The smaller copy is made the first
time a picture is opened and kept beside its thumbnail; the next picture's
is fetched ahead. Moving on drops whatever was still on its way. The preview
box under the tag list shows the smaller copy and never fetches the picture
itself.

## File details

F2 on a selected file (or `i` in the viewer) opens its details: hashes,
ratings on every rating service, notes and known urls, all editable.

## Sharing with friends: roles and content rules

Every key and account has a role beside its permissions. On the agents
& keys page, content rules hide files with certain tags: from guests,
from users and guests, from everyone but admins, or from specific keys. For those keys the files do not exist anywhere Hyrust serves them,
including the Hydrus-compatible API and MCP tools.

Tagging rules, on the same page, keep a key from tagging certain files
while it still sees them: files from a site (`e621.net` covers its
subdomains), files a subscription you tick brought in, or files carrying a
tag you choose. They are meant for a key
handed to an AI tagger, so it leaves alone what arrived already tagged.
The daemon refuses those edits whichever API they come through, and the
MCP server tells the agent which rule stopped it (`tagging_rules` lists
them). Each rule has a button that removes tags already on the
files it names, after showing how many: those an AI key applied, or
every tag in a tag service you choose (for a tagger that wrote to a
service of its own). Everything else stays.

## Accounts and the booru

`hyrustd` also serves a booru on port 8872 (`--booru-bind`, `--no-booru`):
an e621-style front end for browsing, with sign-in and sign-up. People
have accounts with a role: guests (anyone not signed in, when you allow
it), users, moderators, admins and one owner. Sign-up makes users: open,
waiting for a moderator's approval, or straight in with an invite code (a
use limit and an expiry); approval and invite codes can both be on.
Moderators approve sign-ups; admins make users moderators and hand out
invite codes; the owner makes admins. The accounts page manages all of
it, and `hyrust user ...` does on a stopped library (`hyrust user add NAME
--role owner` makes the owner; an admin key holder can also claim
ownership on the accounts page).

Someone causing trouble can be kicked or banned from the accounts page,
for a time or for good, with a reason. It signs them out at once, and when
they try to connect they are told what happened, why, and how long is
left. Admins can block addresses or ranges as well (the ones an account
lately connected from, or typed in), which stops everyone there on the
app, the booru and the API. Kicks, bans, lifts and who signed up with
which invite code are all in the audit log.

Signed in, the booru is one's own: a home page of new posts from the
tags and searches one follows, favourites, up and down votes, collections
(private until made public), a tag blacklist, a page with an avatar and a
few words, and requests for a subscription that whoever you let decide
accepts or denies on the app's accounts page. Right-clicking a tag
follows or blacklists it. An account still waiting for approval (the
"unverified" role) can sign in and keep a profile and favourites, and
gets the rest once approved.

"Surprise me" puts whatever is listed in a new order: the posts most like
the ones the account favourited or voted up, and least looked at, first
(a shuffle for a guest, or with nothing liked yet). The booru keeps which
posts an account has opened for this, up to "three times or more".

The slideshow page takes tags (with `-tag` to leave pictures out), the
places to draw from (home, posts, favourites, any collections), and how
long pictures stay and fade. Under "frequency" a tag can be made to come
up more or less often (high, medium, low, rare). The show covers the
screen; the stop button and a guide to the keys come back when the mouse
moves, with a settings panel on the left (folded until clicked) that
changes the timing, the tags, the places and stream mode while the show
runs. The arrow keys skip forward and back, space pauses and resumes, and
Escape stops it. While paused the button says so and stays; the wheel
zooms and a drag moves the picture.

A Hyrust that takes no sign-in (`--no-auth`) has no accounts, but its one
person keeps the same things on the booru: a picture, a name of their
choosing (set in the booru's settings), favourites, votes, collections,
a blacklist and the searches they follow.

No other service is needed to host this: Hyrust keeps the accounts itself
(passwords as Argon2id hashes, sessions as hashed random tokens). Wrong
passwords make guessing wait (five from one place for one name, then
thirty seconds doubling up to a quarter of an hour) and sign-ups are
limited to ten an hour from one address. Someone who forgets their
password uses the recovery code they made in the booru's settings
("forgot password?" on the sign-in page); without one, an admin sets them
a new password. To put it on the internet, run
it behind HTTPS (`--tls`, or a reverse proxy or tunnel that adds it).

Accounts can come from another service instead: an OpenID Connect
provider (Authentik, Keycloak, Authelia, Zitadel, Google...), a reverse
proxy that has already signed people in (`Remote-User` / `Remote-Groups`
from addresses you trust), or a service pushing users and roles to `POST
/api/v1/accounts/sync`. Groups map to roles; the owner sets this up on
the accounts page.

### Reported posts and the audit log

Anyone with an approved account can report a post on the booru. The
report names which of the post's tags are the trouble (one at least, when
the post has any), with a few words about why if they like. In the app,
the accounts page has a post review card for those who may review (the
account settings name the least role, and any accounts besides). It lists
the accounts with reports waiting rather than the posts; opening one shows
what that account reported as a grid that can be searched by tags, each
post with the tags its report named. For the picked posts a reviewer can:

- block the image for the account that reported it, and nobody else;
- block tags for that account, picked from the tags the reports named or
  any other the reviewer types: the account then sees no post with one of
  them, and nobody else is affected;
- delete the image (it goes to the trash, gone for everyone);
- dismiss the reports.

A reported post is gone from the booru for the one who reported it at
once, without waiting for the staff (a dismissed report brings it back).
All of this is the booru's alone: what is blocked for an account there
does not change what that account sees in the app or through the API.

Each of those, and every change to accounts, invites, the account
settings and subscription requests, is a line in the audit log, which has
its own page on the rail. Report decisions, role changes and disabling an account can be
undone from there.

### The rail's right-click menus

The trash button shows how many files are in the trash, as the inbox
button does for the inbox. Right-clicking a rail button offers what can
be done to all of it at once: empty the trash, archive everything in the
inbox, and pause every subscription. Pausing all remembers which
subscriptions were running; "resume as it was" starts those again and
leaves alone any that were paused before, or paused or resumed by hand
since. Queries keep their own pauses throughout.

## Bluesky and X

Bluesky profiles, posts and the "bluesky user media" gallery generator
work without a login through the public AppView API and download the
original blobs. X posts (`x.com/.../status/...`) use the keyless embed
service; X timelines use the official API v2, which is pay-per-use and
needs your app's bearer token as an `Authorization` header for
`api.x.com` under settings → network → headers.

## Tag siblings and parents

Siblings collapse a tag onto another for display and search; parents add
a tag whenever its child is present. They migrate from Hydrus and are
edited on the settings page. Stored tags are never rewritten.

## Hydrus Client API

`hyrustd` also serves the Hydrus Client API (version 97) on port 45869 by
default (`--hydrus-bind`, or `--no-hydrus-api`), so Hydrus Companion,
Hydrus Web and other Client API tools work against Hyrust: give them the
address and an access key from the agents & keys page. Searching, file
metadata, files and thumbnails, importing by bytes or url, tags, notes,
urls, cookies, headers, pages and tag siblings and parents are covered;
ratings, duplicates and render are not yet.

## Run in a container (Linux, TrueNAS SCALE)

The repository ships a `Dockerfile` and a `docker-compose.yml`. The image is
a bare Alpine with three static binaries (`hyrustd`, `hyrust`, `hyrust-mcp`)
and the built web app; nothing is compiled from C because every dependency
is pure Rust.

```sh
docker compose up -d --build        # or paste docker-compose.yml into TrueNAS Apps as a custom app
```

The library lives on the `/library` volume and is created on first start.
A library that adopted Hydrus's `client_files` in place needs that directory
mounted at the same absolute path inside the container, as the compose file
shows. For the first access key set `HYRUST_CREATE_KEY=web` once, start the
container, read the key from its log, then remove the variable. Daemon
settings are environment variables: `HYRUST_ROOT`, `HYRUST_BIND`,
`HYRUST_WEB_DIR`, `HYRUST_JOB_WORKERS`, `HYRUST_CREATE_KEY`.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all
```

## License

Hyrust is under the [MIT License](LICENSE). Bundled third-party code keeps its
own license: Blockly in `apps/booru/vendor/` is Apache-2.0 (its `LICENSE` is
beside it). The optional `zenwebp` thumbnail encoder is AGPL-3.0; building with
that feature makes the binary AGPL.
