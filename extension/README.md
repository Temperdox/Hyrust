# Hyrust companion extension

A small browser extension for Firefox, Brave, Opera GX (and Chrome, Edge
and other Chromium browsers) that sends the login cookies of chosen sites
to your Hyrust. Sites such as pixiv and fanbox have no API keys: they only
answer a logged-in browser, so Hyrust's downloader needs that browser's
session cookie. Pasting it by hand works (settings page, "site cookies");
the extension does it in one click and can repeat it on a schedule so the
session never goes stale.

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

1. In Hyrust, open the agents & keys page and create a key with the
   "cookies, headers and network" permission (nothing else is needed).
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

## What it sends

For every listed site, every cookie the browser has for it (name, value,
path, expiry, secure and httpOnly flags), as one
`POST /api/v1/network/cookies` with `replace_domains: true`, to the Hyrust
address you entered and nowhere else. Nothing runs on the pages you
visit: the extension has no content scripts. The address and key are kept
in the browser's extension storage.

## Files

- `manifest.json`: the Chromium manifest: permissions (`cookies`,
  `storage`, `alarms`, `activeTab`) and optional host permissions, asked
  for when first needed for the listed sites and the Hyrust address.
- `build.py`: packages both variants. Firefox's manifest differs in three
  things: a background page in place of a service worker, an add-on id,
  and the statement that login data is sent (to the address you enter).
- `core.js`: settings, collecting cookies, the request.
- `background.js`: sends on request, on schedule, and after a permission
  the popup was waiting for.
- `popup.html`, `popup.js`: the settings and the buttons.
