# Hyrust companion extension

A small browser extension for Firefox, Brave, Opera GX (and Chrome, Edge
and other Chromium browsers) that does two things:

- **Right-click, "Send to Hyrust".** On an image or a video: that file. On
  a page: the pictures on it. On a link: what it points to.
- **Login cookies.** Sites such as pixiv and fanbox have no API keys: they
  only answer a logged-in browser, so Hyrust's downloader needs that
  browser's session cookie. Pasting it by hand works (settings page, "site
  cookies"); the extension does it in one click and can repeat it on a
  schedule so the session never goes stale.

## Get it

Each release has two zips: `hyrust-companion-<version>-chromium.zip` and
`hyrust-companion-<version>-firefox.zip`. From a checkout,
`python extension/build.py` writes the same zips and the unpacked folders
into `extension/dist/`.

## Install

**Brave.** Unzip the chromium zip somewhere it can stay. Open
`brave://extensions`, switch on "Developer mode" (top right), press "Load
unpacked" and pick the unzipped folder.

**Opera GX.** Unzip the chromium zip somewhere it can stay. Open
`opera://extensions`, switch on "Developer mode", press "Load unpacked"
and pick the unzipped folder.

**Firefox.** Firefox only keeps add-ons that Mozilla has signed.

- To try it: open `about:debugging#/runtime/this-firefox`, press "Load
  Temporary Add-on" and pick `manifest.json` in the unzipped firefox
  folder. It is removed when Firefox closes.
- To keep it: sign in at addons.mozilla.org, open the Developer Hub,
  "Submit a New Add-on", choose "On your own" (it is then not listed on
  the site), and upload the firefox zip. Mozilla signs it, usually within
  minutes, and gives back an `.xpi`; open that file in Firefox. Firefox
  Developer Edition, Nightly and ESR can instead set
  `xpinstall.signatures.required` to false in `about:config` and install
  the zip from `about:addons` ("Install Add-on From File").

Needs Firefox 128 or later.

## Set it up

1. In Hyrust, open the agents & keys page and create a key with "import
   and delete files" (for right-click sending) and "cookies, headers and
   network" (for cookies). Either alone is enough for its half.
2. Click the extension. Enter the Hyrust address (`http://127.0.0.1:8787`
   on the same computer, or `http://your-server:8787`) and the key, then
   "test": the browser asks once to let the extension talk to that
   address.
3. List the sites, one per line (`pixiv.net`, `fanbox.cc`). While you are
   on a site, "add <site>" puts it in the list.
4. Log in to each site in this browser, then "send cookies now". The
   browser asks once for permission to read those sites' cookies.

Hyrust replaces its cookies for the sent sites with the snapshot, so a
new login in the browser followed by another send is all a change takes.
Hyrust's settings page lists what it holds, with values masked. "Send
again by itself" repeats the send every 6 hours, day or week.

On Firefox the popup closes while the browser asks its permission
question; the send still happens. Open the popup again to see the result.

## Sending by right-click

- **Send to Hyrust** (images) **/ Send video to Hyrust**: the file under the
  pointer. Hyrust records the page as the file's source, so a rule or a
  search by site finds it even when the image lives on another host
  (x.com pictures are on pbs.twimg.com; they are asked for at original
  size). If the image is a thumbnail linking to a post Hyrust has a
  downloader for (e621, pixiv and so on), or the page itself is such a
  post, the downloader is used instead: it gets the original file with
  its tags. When the site will not give Hyrust the post (x.com hides
  posts marked sensitive from anyone not signed in), the file shown in
  the browser is taken instead, with the post as its source.
- **Look up image, then send to Hyrust** (images): Hyrust first asks
  its reverse image searches which post the image comes from. If that
  is on a site Hyrust has a downloader for (e621 and pixiv are built
  in), it takes that post: the original file with its tags, not the
  repost. Otherwise the image is taken as "Send to Hyrust" would and
  tagged `source:<site>` (`source:x.com`), and the notification says
  why no original was had. An image Hyrust already has asks nothing.

  The searches are asked in this order, stopping at the first that
  leads to a post Hyrust can download. e621 needs no key; the other two
  are used once their key is in Hyrust's settings:

  1. e621's own image search, over e621's posts. It only reads images
     from sites on e621's list of upload sources (x.com's image host is
     one). Hyrust leaves ten seconds between these searches.
  2. [FuzzySearch](https://fuzzysearch.net) (e621, FurAffinity, Weasyl,
     Twitter): under headers, domain `api.fuzzysearch.net`, name
     `x-api-key`. Hyrust asks at most one every 5 seconds.
  3. [SauceNAO](https://saucenao.com) (boorus, pixiv and more): under
     query parameters, domain `saucenao.com`, name `api_key`. It sits
     behind a challenge page, so FlareSolverr must be set up. Hyrust
     asks at most one every 8 seconds and 90 a day.

  Each one asked is sent the image's address and fetches the image
  itself.
- **Ask for tags, then send to Hyrust** (images): the page asks for
  tags, separated by commas, and the image is sent with them (on top of
  the tags set in the companion). The last answer is offered again.
  Cancel sends nothing.
- **SauceNAO reverse image search** (images): opens SauceNAO's own
  results for the image in a new tab. Nothing is sent to Hyrust.
- **Send page to Hyrust**: if Hyrust has a downloader for the page (a
  post, a search, an artist), it goes through it. Otherwise the extension
  reads the page for its pictures and videos and sends those: only ones at
  least 200 pixels each way (no icons or avatars), a picture inside a link
  to an image file is taken from the link (the full-size one), up to 500.
  It sees what is on the page now, so scroll first on pages that load as
  you go.
- **Send link to Hyrust**: the link's target, as a page Hyrust knows or as
  a file.

Hyrust downloads at its usual careful pace and skips what it already has.
A notification says how it ended: "Added to Hyrust", "Already in Hyrust:
skipped" (known by its address at once, or by its content once
downloaded), or why it could not be downloaded; for a page, how many were
new, skipped and failed. The popup shows the last result. Tags
entered in the popup ("tags for what you send") are added to every file
sent this way. A picture the page draws itself (a `blob:` or `data:`
address) has no address to download from and cannot be sent.

## Adding games to Nexus

On a game's page (F95zone, DLsite, itch.io, TFGamesSite or any other),
right-click and choose **Add this game to Nexus**, or right-click a link to
one and choose **Add linked game to Nexus**; the popup's **add this game to
Nexus** button does the same for the page in front. The companion first
sends the cookies of the sites listed in the popup (so a page that needs
you signed in, like F95zone, can be read), then Hyrust adds the game and
reads its page for the title, cover, screenshots, tags and downloads. A
page already in the library is not added twice: the notification says
"Already in Nexus". This needs a key that may "import and delete files".

A game you deleted from Nexus can be added again like any other, unless
you marked it as a bad game when you deleted it (or later, in the desktop
app's Nexus settings). A bad game is not added unasked: the notification
says so, and the popup's button on its page reads **add this game
anyway**, which adds it. On a page of F95zone, DLsite, itch.io or
TFGamesSite the popup also says at once, when opened, whether the game is
in Nexus or marked as bad; for that it sends that page's address to your
Hyrust. No other page's address is sent unless you press a button.

## What it sends

For cookies: for every listed site, every cookie the browser has for it
(name, value, path, expiry, secure and httpOnly flags), as one
`POST /api/v1/network/cookies` with `replace_domains: true`.

For a right-click send: the page's address and title, the link's address
if the image is in one, and the image addresses, as one
`POST /api/v1/import/web`. Hyrust does the downloading.

Both go to the Hyrust address you entered and nowhere else. Nothing runs
on the pages you visit until you choose "Send page to Hyrust", which reads
that one page for its image addresses. The address and key are kept
in the browser's extension storage.

## Files

- `manifest.json`: the Chromium manifest: permissions (`cookies`,
  `storage`, `alarms`, `activeTab`, `contextMenus`, `scripting`,
  `notifications`) and optional host permissions, asked
  for when first needed for the listed sites and the Hyrust address.
- `build.py`: packages both variants. Firefox's manifest differs in three
  things: a background page in place of a service worker, an add-on id,
  and the statement that login data is sent (to the address you enter).
- `core.js`: settings, collecting cookies, the request.
- `background.js`: the right-click menu; sends cookies on request, on
  schedule, and after a permission the popup was waiting for.
- `popup.html`, `popup.js`: the settings and the buttons.
