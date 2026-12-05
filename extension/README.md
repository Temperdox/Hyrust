# Hyrust companion extension

A small Manifest V3 browser extension (Chrome, Edge, Brave; Firefox with the
same files once it is packaged) that sends the login cookies of chosen sites
to a Hyrust daemon. Sites such as pixiv have no API keys: their web API only
answers a logged-in browser, so the daemon's downloader needs that browser's
session cookie. Pasting it by hand works (settings page, "site cookies");
the extension does it in one click and can repeat it on a schedule so the
session never goes stale.

## Install (unpacked)

1. Open `chrome://extensions`, switch on "Developer mode", choose "Load
   unpacked" and pick this `extension/` folder.
2. In Hyrust, open the agents & keys page and create a key with the
   "cookies, headers and network" permission (nothing else is needed).
3. Click the extension, enter the Hyrust address (`http://your-server:8787`),
   the key and the domains, one per line (`pixiv.net`). Save.
4. Log in to the site in this browser, then "send cookies now". The browser
   asks once for permission to read those sites' cookies and to talk to the
   Hyrust address.

The daemon replaces its cookies for the sent domains with the snapshot, so
a re-login in the browser followed by another send is all a change takes.
The settings page lists what it holds, with values masked.

## What it sends

For every listed domain, every cookie the browser has for it (name, value,
path, expiry, secure and httpOnly flags), as one `POST /api/v1/network/cookies`
with `replace_domains: true`, to the configured server only. Nothing else
leaves the browser, and nothing runs on the pages you visit: the extension
has no content scripts.

## Files

- `manifest.json`: permissions (`cookies`, `storage`, `alarms`) and optional
  host permissions requested at send time for the listed domains and the
  Hyrust address.
- `background.js`: collects and sends; the periodic alarm.
- `popup.html`, `popup.js`: the settings and the send button.
