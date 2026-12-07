# The guide's words. PARTS is a list of (part title, [sections]); a section is
# (id, title, [blocks]); a block is one of
#   ("p", html)  ("h", sub-heading)  ("ul", [html])  ("tip", html)
#   ("fig", image, caption, [steps])   steps are numbered as the marks on the picture
#   ("figs", [(image, caption)])       small pictures side by side
#   ("keys", [(key, what)])  ("table", [head], [[cell]])
PARTS = [
("Getting started", [
("what", "What Hyrust is", [
  ("p", "Hyrust is a media library you run yourself: it keeps your pictures and videos, their tags, where they came from, and the sites you follow for more. It is a from-scratch rebuild of the ideas in the Hydrus client, in Rust, with a web interface instead of a desktop program."),
  ("p", "One program, <code>hyrustd</code>, does the work and serves three things:"),
  ("ul", ["<b>The app</b>: the management interface this guide spends most of its time in. Searching, tagging, downloading, duplicates, accounts, settings.",
          "<b>The booru</b>: a second, simpler front end for browsing, made for sharing with friends. People sign up, favourite, vote, make collections and report posts.",
          "<b>The API</b>: everything the app does goes through it, so scripts, AI agents (through the MCP server) and Hydrus-compatible clients can do the same with a key you give them."]),
  ("fig", "app-overview", "The app, with a file selected in the archive.", [
    "<b>The rail</b>: one button per place. Inbox and trash carry a count.",
    "<b>Pages</b>: every search you keep open is a tab here, stored in the library so they follow you to any browser.",
    "<b>Search</b>: the tags and conditions that decide what the grid shows, and how it is sorted.",
    "<b>Tags</b>: the tags of what is selected, or of the whole page when nothing is.",
    "<b>Preview</b>: the selected file, with its type, size and creator.",
    "<b>The grid</b>: the files. Thumbnails keep their shape and are never stretched.",
    "<b>The status bar</b>: counts, running downloads, the connection, stream mode and the theme."]),
  ("tip", "Every picture in this guide is the real app, filled with safe-rated posts from <a href='https://e926.net'>e926</a> downloaded by Hyrust's own downloader. The accounts, keys, routes and cookies shown are made up for the guide."),
]),
("install", "Installing and first start", [
  ("p", "Download Hyrust for your computer from the <a data-repo='/releases'>releases page</a>."),
  ("ul", ["<b>Windows</b>: <code>hyrust-&lt;version&gt;-windows-x64-setup.exe</code>. It installs for you alone, with no admin prompt, and can start when you sign in. There is a zip as well.",
          "<b>macOS</b>: <code>hyrust-&lt;version&gt;-macos-universal.dmg</code>. Drag Hyrust to Applications. It is not notarized: the first time, right-click it and choose Open.",
          "<b>Linux</b>: <code>hyrust-&lt;version&gt;-linux-x64-desktop.tar.gz</code>. Unpack it and run <code>./install-desktop.sh</code> (add <code>--autostart</code> to start at sign-in).",
          "<b>A server or NAS</b>: run <code>hyrustd</code> in a container. The repository has a Dockerfile and a compose file; see the README's container section."]),
  ("p", "Starting Hyrust starts everything: the library, the app and the booru. It sits in the system tray (the menu bar on macOS). Right-click the icon to open Hyrust or the booru, stop or start either, or quit."),
  ("p", "Out of the box everything stays on your own computer and asks for no sign-in. To reach it from a phone or another computer, set <code>host = \"0.0.0.0\"</code> in <code>desktop.toml</code>; Hyrust then asks for keys and accounts, and writes the first admin key to <code>admin-key.txt</code> beside it."),
  ("tip", "The app is served on port <b>8787</b> and the booru on port <b>8872</b> unless you choose otherwise."),
]),
("rail", "Finding your way: the rail", [
  ("fig", "app-rail", "The rail. Hover a button for what it does.", [
    "<b>Files</b>: everything, inbox and archive together.", "<b>Inbox</b>: new files you have not decided on yet.", "<b>Archive</b>: files you kept.", "<b>Trash</b>: files on their way out.",
    "<b>Subscriptions</b>: searches Hyrust checks for you.", "<b>Downloader</b>: bring files in by hand.", "<b>Duplicates</b>: decide pairs that look alike.", "<b>Low quality</b>: small or blown-up pictures.",
    "<b>Statistics</b>: what the library and the daemon are doing.", "<b>Agents &amp; access keys</b>: keys, and what each may see and do.", "<b>Accounts</b>: people, roles, sign-up, reports.", "<b>Audit log</b>: who did what, with undo.", "<b>Settings</b>: library, backups, stream mode, network."]),
  ("p", "Right-click a rail button for what can be done to all of it at once: <b>archive everything</b> in the inbox, <b>empty the trash</b>, or <b>pause every subscription</b> (and later resume them as they were)."),
  ("fig", "app-trash", "Right-clicking the trash.", ["Right-click the trash button.", "Choose <b>empty the trash</b>. Hyrust asks before deleting anything from disk."]),
]),
("pages", "Pages, counts and notices", [
  ("fig", "pages", "The top bar and the status bar.", [
    "<b>Pages</b>: your open tabs. Rail buttons reuse the page that already shows that place.",
    "<b>New page</b> (Ctrl+T): another search beside the ones you have.",
    "<b>Counts</b>: files, inbox and tags in the library.",
    "<b>Pages synced</b>: pages and arrangements are stored in the library, not in this browser."]),
  ("fig", "notices", "The bell.", ["Click the bell. Its badge counts what you have not looked at.", "Finished downloads and subscription checks, each with a link that opens what it brought in as a page."]),
]),
]),
("Your files", [
("search", "Searching", [
  ("p", "A search is a list of terms. Every term narrows the page; the grid always shows what all of them leave."),
  ("fig", "app-search-suggest", "Typing a term.", ["Type in the box. <code>tag</code> includes, <code>-tag</code> excludes, <code>namespace:*</code> takes a whole namespace, and <code>system:</code> opens the conditions on the file itself (size, type, dimensions, time).", "Suggestions come with how many files carry each tag. Enter takes the first; click any other."]),
  ("fig", "app-search-terms", "A search of three terms.", [
    "<b>The terms</b> in force.",
    "<b>Sort</b>: what to order by, and which way round. <b>Arrange</b> is covered <a href='#arrange'>below</a>.",
    "<b>File domain</b> (where to look: my files, trash…) and <b>tag domain</b> (which tags count: all known tags, or one tag service).",
    "<b>How many files</b> the search found.",
    "<b>New page</b>: open this search as its own tab and keep it."]),
  ("fig", "app-taglist", "The tag list beside the grid.", ["Order the list: as stored, by count, or a to z.", "Filter the list as you type.", "Click a tag to add it to the search.", "The minus excludes it."]),
]),
("select", "Selecting and the right-click menu", [
  ("fig", "app-select-menu", "Three files selected in the inbox.", [
    "The inbox, with its count.",
    "Click selects one file. Ctrl+click adds or removes one; Ctrl+A takes all.",
    "Right-click for everything that can be done to the selection: full view, tags, details, archive, copy, arrange, trash.",
    "The status bar says how many are selected."]),
  ("keys", [("Enter", "open in full view"), ("F2", "details, ratings, notes and urls"), ("F3", "manage tags"), ("F7", "archive (or send back to the inbox)"), ("Delete", "send to the trash"), ("Ctrl+A", "select all"), ("Esc", "clear the selection"), ("Ctrl+T", "new page")]),
  ("tip", "<b>Inbox, archive, trash.</b> New files land in the inbox. Archiving one says “I have looked at this and I am keeping it”. The trash holds files until you empty it. “Remove as if never imported” also forgets the file was ever here, so a downloader may bring it back."),
]),
("viewer", "Full view", [
  ("fig", "app-viewer", "A picture in full view.", [
    "The picture. Double-click closes; Ctrl+wheel zooms; drag pans; the wheel moves to the next or previous file.",
    "The tags of the file on screen.", "Where you are in the page.", "Type, dimensions, size and whether it is archived.", "Send to the inbox or archive (F7), trash (Del), back (Esc)."]),
  ("p", "<b>Large pictures open in steps.</b> A big picture first shows its thumbnail, then a compressed copy (at most 1600 px), then the original, so you are never looking at an empty screen. The next picture is fetched ahead, and a picture you skip past stops downloading."),
]),
("details", "Details, notes and urls", [
  ("fig", "app-details", "File details (F2).", [
    "<b>Hashes</b>: sha256, md5 and sha1, each with a copy button.",
    "<b>Tags</b>, one group per tag service. A tag an AI agent applied carries an <b>AI</b> badge.",
    "<b>Notes</b>: as many as you like, each with a name.",
    "<b>Urls</b> the file is known from. Add one by hand at the bottom."]),
]),
("tags", "Tagging", [
  ("fig", "app-manage-tags", "Manage tags (F3) for one or many selected files.", ["Pick the tag service to edit. Tags that came with a download live in <b>downloader tags</b>; your own go in <b>my tags</b>.", "Type a tag. Enter picks the suggestion; Shift+Enter adds exactly what you typed.", "The tags on the selection. The cross removes one."]),
  ("p", "<b>Siblings and parents</b> (in settings) tidy tags without editing files: a sibling shows one tag as another (<code>scenery</code> as <code>landscape</code>), a parent adds a broader tag wherever a narrower one is (<code>fox</code> also means <code>canine</code>)."),
  ("fig", "settings-siblings", "Tag siblings and parents, in settings.", []),
  ("p", "<b>Source tags</b> mark each download with the site it came from, such as <code>source:e926</code>, so you can always search by origin."),
  ("fig", "settings-source-tags", "Source tags, in settings.", []),
]),
("arrange", "Arranging files by hand", [
  ("fig", "app-arrange", "Arrange mode.", ["Turn on <b>arrange</b>.", "The hint confirms it: drag thumbnails to reorder; selected files move together.", "Drag a thumbnail to where it belongs."]),
  ("tip", "Arranging edits the files' import times, so the new order is the real order: it shows on every page, in the booru, and for every viewer that sorts by import time. It is not a private order for one page."),
]),
]),
("Bringing files in", [
("downloader", "The downloader", [
  ("fig", "dl-overview", "The downloader page.", ["<b>New import</b>: choose a way in, then queue it.", "<b>Jobs</b>: everything queued, running and done, with a progress bar.", "<b>The selected job</b>: every url it handled and what became of it, with its log.", "Running downloads also show here, on every page."]),
  ("p", "There are five ways in:"),
  ("ul", ["<b>Local files</b> uploads from your computer.", "<b>File urls</b> takes direct file urls and post urls; posts from known sites are parsed for the file, tags, sources and notes.", "<b>Server paths</b> imports folders that are already on the machine <code>hyrustd</code> runs on.", "<b>Gallery</b> runs a tag search on a site (e621, e926 and e6ai are built in; downloaders imported from Hydrus work too) and takes up to the number of files you set.", "<b>Watcher</b> keeps checking one address for new files."]),
  ("figs", [("dl-local-files", "Local files."), ("dl-gallery", "Gallery."), ("dl-watcher", "Watcher."), ("dl-server-paths", "Server paths.")]),
  ("p", "Every import can carry tags for all its files, skip the inbox, allow files you deleted before, and leave through a network route of your choosing."),
  ("tip", "Hyrust is deliberately gentle with the sites it downloads from: a gap between requests, and hourly and daily limits per site. The limits are listed under <a href='#network'>network</a>."),
]),
("subs", "Subscriptions", [
  ("p", "A subscription is a search Hyrust repeats for you. Subscriptions are grouped in <b>collections</b>: one site, and the things you follow there."),
  ("fig", "subs-overview", "The subscriptions page.", ["<b>Needs attention</b>: checks that failed.", "<b>Recent checks</b>: what ran and how many new files it found. <b>Open</b> shows them as a page.", "<b>Import</b> a collection somebody sent you.", "<b>New collection</b>.", "A running collection. Click it to open.", "A paused one."]),
  ("fig", "subs-open", "An open collection.", ["The site, how it is checked, and its limits.", "<b>Heat</b>: how much this collection has been bringing in.", "Check all now, pause, settings, export.", "<b>Follow</b> something new: tags, an artist, a creator id.", "A query: what it searches, when it last ran, when it runs next.", "Check one query now, pause it, or open more options.", "The collection's recent runs."]),
  ("fig", "subs-new", "Making a collection.", ["Click <b>new collection</b>.", "Name it.", "Choose the site.", "Optionally the first thing to follow.", "<b>Create</b>."]),
  ("fig", "subs-settings", "A collection's settings.", ["Name.", "Site.", "Network route (by domain unless you say otherwise).", "How often to check, and how many files to take on the first and on later checks.", "Tags to put on every file it brings in.", "<b>Save</b>."]),
  ("h", "Sharing a collection"),
  ("p", "<b>Export</b> saves a collection as a small file: its site, its queries, its limits and tags. Nothing about your files or your account goes into it. Send the file to a friend; they use <b>import</b>."),
  ("fig", "subs-import", "Importing a collection called “goodies”.", ["Hyrust recognises the site the collection is for.", "Add it to a collection you already have for that site. Queries you already follow are left as they are.", "Or make it a new collection.", "Confirm."]),
  ("fig", "subs-import-new", "Importing as a new collection.", ["The name it came with is filled in; change it if you like. It starts paused, so nothing downloads until you resume it.", "Create it."]),
]),
("hydrus", "Moving over from Hydrus", [
  ("p", "Settings → library → <b>move over from Hydrus…</b> brings a Hydrus client's library into Hyrust, with its subscriptions and downloaders. It is a move, not a sync: once you are in Hyrust, Hyrust is where the library lives. Subscriptions arrive paused so nothing runs before you have looked."),
  ("fig", "settings-library", "Library, backups and repair, in settings.", []),
  ("p", "The same card sets up <b>database backups</b> (everything but the media itself, kept in a folder on another drive) and <b>repair</b>, which checks that every file is where the library says and downloads lost ones again from their recorded urls."),
]),
]),
("Keeping the library tidy", [
("dupes", "Duplicates", [
  ("fig", "dupes-overview", "The duplicates page.", ["How many pairs are waiting and how many groups you have made.", "<b>Find more pairs</b>: compare every file with every other. A distance of 0 finds exact matches only; higher finds looser ones.", "<b>Settle in bulk</b>: let Hyrust decide every waiting pair by the factors you tick and weigh.", "The keys."]),
  ("fig", "dupes-diff", "Deciding a pair, with the differences shown.", ["The left file. Underneath: its dimensions, size and tags, green where it is the better of the two.", "The right file, red where it is the worse.", "Hyrust's verdict and its reasons. Click it to accept.", "Same quality, alternates, not related, or skip for now.", "Or say the right one is better."]),
  ("keys", [("1", "left is better: trash the right"), ("2", "right is better: trash the left"), ("3", "same quality: keep both"), ("4", "alternates"), ("5", "not related"), ("D", "mark the differences in red"), ("Space", "skip for now")]),
  ("p", "“Better” copies the other file's tags and urls onto the keeper before the loser goes to the trash, so nothing you knew about either copy is lost. Skipped pairs come off the count shown, and are named beside it."),
]),
("quality", "Low quality pictures", [
  ("fig", "quality", "The low quality page.", ["Choose what to look for (small, or blown up from something smaller) and the threshold. <b>Scan</b> looks at files not yet examined; it uses half your processor's cores.", "The page is an ordinary search, here <code>system:detail&lt;600</code>, so you can add terms.", "The files it found. Deal with them like any others."]),
  ("tip", "The figure is an estimate. A picture that is soft everywhere, such as fog or a blurred photo, reads as enlarged too."),
]),
("stats", "Statistics", [
  ("fig", "stats", "The statistics page.", ["The daemon: version, jobs, the APIs and who is connected, and network use.", "The library in numbers.", "Activity over time: imports, trashed, purged, tag changes.", "Imports by period."]),
  ("fig", "stats-more", "Further down: growth, storage, file types, inbox progress.", []),
]),
]),
("Sharing your library", [
("roles", "Roles at a glance", [
  ("p", "Every account and every key has a role. Roles decide two things: what somebody may <em>do</em>, and, through content rules, what they may <em>see</em>."),
  ("table", ["Role", "Who", "Can"], [
    ["guest", "Anyone not signed in, if you allow it", "Browse the booru, within the content rules for guests"],
    ["unverified", "Signed up, waiting for approval", "Sign in, keep a profile and favourites"],
    ["user", "An approved account", "Everything on the booru: favourites, votes, collections, reports, subscription requests"],
    ["moderator", "Staff", "Approve sign-ups, review reports"],
    ["admin", "Staff", "Make moderators, hand out invite codes"],
    ["owner", "One person", "Make admins"]]),
]),
("accounts", "Accounts", [
  ("fig", "accounts-overview", "The accounts page.", ["<b>Sign-up and guests</b>, and who decides requests and reports.", "<b>Waiting for approval</b>.", "<b>Post review</b>: accounts with reports waiting.", "<b>Subscription requests</b> from users."]),
  ("fig", "accounts-settings", "How people get in.", []),
  ("ul", ["<b>Guests may browse the booru</b>: without signing in, within the content rules for guests. The app stays closed to them.", "<b>Sign-ups wait for approval</b>, <b>an invite code lets people in at once</b>, or <b>open</b>. Approval and invite codes can both be on: with a code people get in at once, without one they wait.", "Who may accept <b>subscription requests</b> and who may <b>review reports</b>: a least role, plus any accounts you tick."]),
  ("figs", [("accounts-approval", "Approving a sign-up."), ("accounts-add", "Adding an account yourself."), ("accounts-invites", "Invite codes, with a use limit, an expiry and who used each.")]),
  ("fig", "blocks-accounts", "Everyone, with their role.", ["<b>Kick</b> and <b>ban</b> sit with the other things you can do to an account.", "Someone kept out shows it here, with the time left."]),
  ("p", "Change a role with the menu on the right; disable an account, reset its password or remove it underneath. Moderators approve sign-ups; admins make moderators; only the owner makes admins."),
  ("h", "Kicking and banning"),
  ("p", "Both sign the account out everywhere at once and keep it out until the time is up or you lift it. A kick is meant to be short and a ban long, but either can last minutes, days or for good. Moderators and above keep out anyone below their own role."),
  ("fig", "blocks-dialog", "Kicking somebody.", ["Kick or ban.", "How long: one of these, or your own number of minutes, hours or days.", "The reason. They see it.", "Admins and the owner can also block the addresses the account lately connected from, and type more addresses or ranges.", "Do it."]),
  ("figs", [("blocked-app", "What the person sees when they try to connect: what happened, why, and the time left, counting down."), ("blocks-list", "Everyone kept out, with the time left. Lift one to let them back early.")]),
  ("ul", ["<b>An account block</b> follows the account wherever it signs in from. If guests may browse, the person can still look around signed out: block their address too if you want them gone entirely.", "<b>An address block</b> stops everyone at that address, signed in or not, on the app, the booru and the API. Use <b>block an address</b> for someone with no account. A range such as <code>203.0.113.0/24</code> works too.", "Your own address, this computer's own, and very wide ranges are refused, so you cannot lock yourself out. The owner is never kept out by an address.", "Behind a reverse proxy, list the proxy under trusted proxies (accounts page, sign-in services) first. Otherwise every visitor appears to come from the proxy and an address block would stop them all.", "Every kick, ban and lift is in the audit log, and a kick or ban still in force can be undone from there."]),
  ("fig", "accounts-requests", "Subscription requests.", ["Choose what accepting does: add the search to a collection, or accept without adding it (say, because you already follow it).", "Accept, with a word back if you like.", "Or deny."]),
]),
("keys", "Access keys for apps and AI agents", [
  ("p", "A key lets a program use the library: an AI agent through the MCP server, a script, a phone gallery, a Hydrus-compatible client. The key's permissions are the program's permissions, checked on every request."),
  ("fig", "keys-overview", "Agents &amp; access keys.", ["Make a key.", "The keys you have, with their role and permissions. <b>Revoke</b> ends one at once.", "Content rules and tagging rules, below."]),
  ("fig", "keys-new", "A key for a tagging agent.", ["Name it after what will use it.", "Its role, which decides which content rules apply.", "A preset: viewer, tagger, curator, everything.", "Or tick permissions one by one. Each says which MCP tools it unlocks."]),
  ("fig", "keys-list", "The keys, with what each may do.", []),
]),
("rules", "Content rules and tagging rules", [
  ("p", "<b>Content rules</b> hide files with certain tags from guests, from everyone but admins, or from particular keys. For those the files do not exist: searches skip them, and thumbnails and details answer “not found”, in the app, the booru, the API and the MCP tools alike."),
  ("fig", "keys-content-rules", "Three content rules.", []),
  ("p", "<b>Tagging rules</b> keep a key from tagging certain files while it still sees them: files from a site, files a subscription brought in, or files with a tag you choose. They are meant for an AI tagger, so it leaves alone what arrived already tagged. A button on each rule removes tags an AI key already put there."),
  ("fig", "keys-tagging-rules", "A tagging rule.", []),
]),
("reports", "Reported posts", [
  ("p", "Anyone with an approved account can report a post on the booru, naming which of its tags are the trouble. The post is gone for them at once. Staff see the reports on the accounts page, grouped by who reported."),
  ("fig", "accounts-review", "Reviewing one account's reports.", []),
  ("p", "Open an account to see what it reported, each post with the tags its report named. Pick posts, then:"),
  ("ul", ["<b>Dismiss</b> the reports (the posts come back for that account).", "<b>Block these images</b> for the account that reported them, and nobody else.", "<b>Block a tag</b> for that account: it then sees no post with that tag.", "<b>Delete</b>: the file goes to the trash, gone for everyone."]),
  ("tip", "Stream mode does not reach into the review: a reviewer has to see what was reported."),
]),
("audit", "The audit log", [
  ("fig", "audit", "The audit log.", []),
  ("p", "Every change to accounts, invites, account settings, subscription requests and report decisions is a line here, with who did it and when. Signing up with an invite code is a line too, naming the code and who made it, and the invite itself lists who used it. Role changes, disabling an account, kicks, bans and report decisions have an <b>undo</b>."),
]),
]),
("The booru", [
("booru", "Browsing", [
  ("fig", "booru-guest", "The booru as a guest sees it.", ["Sign in, sign up, or carry on as a guest.", "The posts the content rules for guests allow."]),
  ("figs", [("booru-signin", "Sign in, sign up, or browse as a guest.")]),
  ("fig", "booru-home", "Signed in: the home page.", ["Home (new posts from what you follow), posts, favourites, collections, slideshow.", "Search.", "<b>Surprise me</b> reorders what is listed towards what you tend to like and have looked at least. <b>Layout</b> changes the grid.", "The tags of what is listed. Click to search; right-click to follow or blacklist.", "The posts. The heart is a favourite; “new” marks what you have not opened.", "Your account menu.", "Post count, stream mode, themes, and whether the page is following the library live."]),
  ("fig", "booru-search", "Searching.", ["Type tags, with <code>-tag</code> to leave posts out.", "Suggestions with counts, and the namespace each tag is in."]),
  ("fig", "booru-results", "Results.", ["The search.", "How many posts.", "Tags of the results, to narrow further.", "Layout."]),
  ("fig", "booru-layout", "Layout settings.", ["Grid or list, cropped or full pictures, card size, hover text. Changes apply as you click, and are remembered."]),
]),
("booru-post", "Viewing a post", [
  ("fig", "booru-viewer", "The viewer. Large pictures open in steps, as in the app.", ["<b>Open post</b> for its page.", "Where you are in the film strip. Click another picture to jump to it, or use the arrow keys."]),
  ("fig", "booru-post", "A post's page.", ["Search from here.", "Favourite, vote up or down, add to a collection, report.", "Its tags, by namespace. Click one to search for it. Under them: its size, dimensions, rating and date."]),
  ("fig", "booru-collect", "Adding to a collection.", ["Pick one of your collections, or make a new one."]),
  ("fig", "booru-report", "Reporting a post.", ["Tick the tags that are the trouble: one at least.", "Say why, if you like.", "Report. You will not see the post again unless staff dismiss the report."]),
]),
("booru-own", "Favourites, collections and your page", [
  ("fig", "booru-favourites", "Favourites.", ["The count beside the name is how many you have.", "What is listed."]),
  ("fig", "booru-collections", "Collections.", ["Make a new collection.", "Yours. A collection is private until you make it public; other people's public ones show under “from others”."]),
  ("fig", "booru-acct-menu", "The account menu.", ["Your page, home, favourites, collections, account recovery, settings, sign out."]),
  ("fig", "booru-profile", "Your page: a picture, a few words, your collections, and the subscription requests you have made.", []),
  ("fig", "booru-settings", "Your account, in the booru's settings.", ["Your picture. You choose the part to show.", "A few words about you.", "<b>Blacklist</b>: one search per line; posts any line catches are left out of your listings.", "<b>Following</b>: one search per line; their new posts make your home page.", "Password, and a recovery code: the way back in if you forget it."]),
]),
("slideshow", "Slideshow", [
  ("fig", "booru-slideshow", "Setting up a slideshow.", ["What to show: tags, the places to draw from (home, posts, favourites, collections), how often tagged pictures come up, and the timing.", "Start."]),
  ("fig", "booru-slideshow-running", "A slideshow running. Everything but the picture fades away after a moment and comes back when you move the mouse.", ["The settings, to change the timing, tags and places without stopping.", "The keys.", "Stop."]),
  ("keys", [("← →", "back and forward"), ("Space", "pause and resume"), ("Esc", "stop"), ("Wheel / drag", "zoom and move, while paused")]),
]),
("booru-look", "Booru themes", [
  ("fig", "booru-theme-mocha", "The same page in another theme.", []),
  ("p", "The coloured dots in the footer switch theme; the settings page lists them by name. <b>Ambient colour</b> lets the picture on screen tint the page around it."),
  ("figs", [("booru-theme", "Themes, in settings."), ("booru-ambient", "Ambient colour.")]),
]),
]),
("Stream mode", [
("stream", "Showing Hyrust without showing what is in it", [
  ("p", "Stream mode is for screen sharing and streaming. It blurs pictures, or leaves files out entirely, by tag. It is kept in the browser you set it in, and there is one in the app and one in the booru."),
  ("fig", "stream-off", "Stream mode off.", ["The <b>stream mode</b> button in the status bar. Click it to turn stream mode on, as you last had it."]),
  ("fig", "stream-blur", "Stream mode on, blurring.", ["The button says <b>stream mode active</b>. Click to turn it all off again.", "Files that match the blur list show blurred: in the grid, the viewer, the preview and duplicates."]),
  ("fig", "stream-hide", "Stream mode on, blurring and hiding.", ["Still active.", "Files that match the hide list are left out entirely. The count says how many."]),
  ("fig", "stream-settings", "Stream mode in the app's settings.", ["<b>Blur</b> and <b>hide</b> switches, and how strong the blur is.", "<b>Profiles</b>: named pairs of lists. Tick the ones to use; click a name to edit it.", "The lists of the profile being edited: what to blur, and what to hide."]),
  ("h", "Writing the lists"),
  ("p", "The lists use e621's search syntax. Each tag on a line counts on its own; brackets need all of what is inside; <code>~</code> means “or” and <code>-</code> means “not”."),
  ("table", ["Line", "Catches"], [["<code>*</code>", "everything"], ["<code>species:dragon</code>", "files tagged species:dragon"], ["<code>species:*</code>", "any tag in the species namespace"], ["<code>*dragon*</code>", "any tag with the word in it"], ["<code>a b</code>", "files with a, and files with b"], ["<code>( a b )</code>", "files with both"], ["<code>( a ~b ~c )</code>", "a, with b or c"], ["<code>-a</code> at the start of a line", "spares files tagged a"]]),
  ("h", "In the booru"),
  ("fig", "booru-stream-settings", "Stream mode in the booru's settings.", ["Blur posts, hide posts, blur strength.", "Profiles.", "The lists.", "Save the profile."]),
  ("fig", "booru-builder", "The search builder.", ["Drag pieces together: tag, all of, any of, not.", "The line they make. Typing a line here shows it as pieces.", "Add the line to the blur list or the hide list."]),
  ("fig", "booru-cheatsheet", "The cheatsheet is on the same page.", []),
  ("fig", "booru-stream-on", "The booru with stream mode active.", ["The footer button says so. Click to turn it off.", "Hidden posts are not counted."]),
  ("fig", "booru-stream-off", "And off again.", ["Click to turn it back on.", "The theme dots."]),
]),
]),
("Network", [
("network", "Routes, proxies and VPNs", [
  ("p", "A <b>route</b> is a proxy that requests leave through, and the sites it serves by default. Use one when a site only answers from a certain country, or when you want downloads to leave through a VPN."),
  ("fig", "settings-routes", "Three routes.", []),
  ("ul", ["<b>Proxy url</b>: http, https, socks5 or socks5h. A <a href='https://github.com/qdm12/gluetun'>gluetun</a> container is the usual way to turn a VPN into a proxy.", "<b>Domains</b>: the sites that use this route unless a job says otherwise.", "<b>Expected exit country</b>: for a desktop VPN app that tunnels the whole machine, leave the proxy empty and set the country. The route then goes out through the VPN and refuses to run when the VPN is off.", "<b>Test</b> tries the route.", "<b>Default route</b>: what every other site uses."]),
  ("h", "Sites that need a browser"),
  ("fig", "settings-solver", "FlareSolverr.", []),
  ("p", "Some sites put a browser check in front of their pages. Point Hyrust at a <a href='https://github.com/FlareSolverr/FlareSolverr'>FlareSolverr</a> and it gets through those the way a browser would."),
  ("h", "Signing in to sites"),
  ("figs", [("settings-cookies", "Site cookies. Values are stored in the library and never shown again."), ("settings-extension", "The companion extension sends a site's cookies from your browser."), ("settings-headers", "Extra headers per site.")]),
  ("h", "Being polite"),
  ("fig", "settings-limits", "Rate limits, and what the last 24 hours used.", []),
  ("p", "Hyrust paces itself per site: a gap between requests, how many at once, and a cap per rolling day. The built-in limits are deliberately slower than Hydrus's. A limit you add here overrides the built-in one for that site."),
  ("fig", "settings-params", "Query parameters added to requests for a site.", []),
]),
]),
("Making it yours", [
("themes", "Themes and background pictures", [
  ("fig", "themes", "The theme controls.", ["Six colour themes.", "Light or dark.", "Stream mode sits beside them."]),
  ("fig", "theme-light", "The light theme.", []),
  ("fig", "settings-backdrop", "Background pictures, in settings.", []),
  ("p", "Background pictures let the app show files from your library behind the interface. Stream mode is obeyed: a picture it would blur or hide is never used."),
]),
("connect", "Hyrust Connect: an app for somebody else's Hyrust", [
  ("p", "Hyrust Connect is a small Windows app for people who use a Hyrust they do not run: a friend's, or your own on a server. It is one window with the app and the booru in it, and a list of saved connections."),
  ("fig", "connect-page", "The connections page.", ["Your saved connections: open the one in use, switch to another, change it, remove it.", "Add one: a name, the Hyrust address, and the booru's if it is somewhere else (otherwise the same host, port 8872)."]),
  ("fig", "connect-window", "In use: Connect's bar above the app. (Put together from two captures: the bar and the app.)", []),
  ("p", "Download <code>hyrust-connect-&lt;version&gt;-windows-x64.exe</code> from the releases page. It needs nothing installed besides the webview that is part of Windows. You sign in to each Hyrust as you would in a browser."),
]),
]),
]

FAQ = [
  ("How do I remove someone who is causing trouble?", "<p>On the accounts page, <b>kick</b> them for a while or <b>ban</b> them, with a reason they will see. Admins can block their addresses at the same time. See <a href='#accounts'>Accounts</a>.</p>"),
("Where are my files and my database?", "In the library folder: <code>%APPDATA%\\Hyrust</code> on Windows, <code>~/Library/Application Support/Hyrust</code> on macOS, <code>~/.local/share/hyrust</code> on Linux, or wherever you pointed <code>--root</code>. Settings → library shows the exact paths."),
("How do I reach Hyrust from my phone or another computer?", "Set <code>host = \"0.0.0.0\"</code> in <code>desktop.toml</code> and restart. Hyrust then asks for a key or an account. The first admin key is written to <code>admin-key.txt</code> beside the config. To put it on the internet, run it behind HTTPS."),
("What is the difference between the app and the booru?", "The app manages the library: importing, tagging, duplicates, accounts, settings. The booru is for browsing and sharing: it is what you give friends. Both show the same files; content rules decide what each person sees."),
("What is the difference between a key and an account?", "An account is a person who signs in with a name and password. A key is for a program. Both have a role, so the same content rules apply to both."),
("Can I let a friend browse without letting them change anything?", "Yes. Give them an account with the <b>user</b> role, or allow guests. On the booru nothing they do changes your files; reports and subscription requests come to you to decide."),
("How do I hide some files from some people?", "Content rules, on the agents &amp; keys page. Name the tags and who the rule applies to: guests, everyone except admins, or particular keys. For them those files do not exist anywhere Hyrust serves them."),
("How do I give an AI agent access, and can it delete things?", "Make a key for it on the agents &amp; keys page and point the MCP server (<code>hyrust-mcp</code>) at it. The agent only gets the tools its key's permissions allow: a key with “search” and “edit tags” cannot trash or delete. Tagging rules can also keep it away from files that arrived already tagged."),
("Stream mode is on but nothing is blurred.", "Check that a profile is ticked and that its lists catch something: <code>*</code> catches everything. Tags are written as they are stored, so a namespaced tag needs its namespace, such as <code>species:dragon</code>."),
("Is stream mode a security feature?", "No. It changes what this browser draws so you can share your screen. Use content rules to keep files from other people."),
("Why are downloads slower than in Hydrus?", "On purpose. Hyrust leaves a gap between requests and caps how much it asks of each site, so it stays a good guest. Settings → rate limits shows the limits and what has been used."),
("A site only works through my VPN. What do I do?", "Add a network route for that site in settings: either a proxy such as a gluetun container, or, for a desktop VPN app, an empty proxy with the expected exit country set so the route refuses to run when the VPN is off."),
("I arranged files on one page. Why did the order change everywhere?", "Arranging edits import times, which is what “newest first” sorts by. That is the point: the order is kept in the library and seen by every viewer."),
("I skipped a duplicate pair. Where did it go?", "Nowhere: it is still waiting. Skipped pairs come off the count shown and are named beside it (“N skipped for now”)."),
("How do I share my subscriptions with someone?", "Open the collection on the subscriptions page and click <b>export</b>. Send them the file. They click <b>import</b> and choose to add it to a collection they have for that site, or make a new one."),
("I forgot my password.", "On the booru's sign-in page, “forgot password?” takes the recovery code you made in the booru's settings. Without one, an admin can set you a new password on the accounts page."),
("A page says it could not load.", "That happens when the server was updated while your tab was open. The app retries and reloads by itself once; if a card with <b>load again</b> shows, click it, or refresh the tab."),
("Can I go back to Hydrus?", "The import is a move in one direction; Hyrust does not write changes back. Keep a backup of your Hydrus folder if you may want it again."),
("Whose pictures are in this guide?", "Safe-rated posts from <a href='https://e926.net'>e926</a>, used to demonstrate the software. The artists are named in the creator tags visible on the thumbnails; each work belongs to its artist."),
]
