// Hyrust companion, background: sends cookies when the popup asks, when
// the schedule comes round, and when the browser has just granted the
// permission a send was waiting for; and sends an image, a link or a page
// from the right-click menu. Nothing is sent anywhere but the Hyrust
// address in the settings.

if (typeof importScripts === "function") importScripts("core.js"); // Chromium; Firefox lists core.js in the manifest

const H = globalThis.Hyrust;
const message = (e) => String((e && e.message) || e);

async function sendNow() {
  await chrome.storage.local.remove("pending_send");
  try {
    const r = await H.send(await H.settings());
    return { ok: true, ...r };
  } catch (e) {
    await chrome.storage.local.set({ last_error: message(e) });
    return { ok: false, error: message(e) };
  }
}

chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
  // Vellum's button on a story page (vellum.js)
  if (typeof msg?.type === "string" && msg.type.startsWith("vellum-")) {
    const fn = VELLUM[msg.type.slice(7)];
    if (!fn) {
      reply({ error: `unknown message ${msg.type}` });
      return false;
    }
    // every failure comes back as {error}, for the button to show
    fn(msg).then(reply, (e) => reply({ error: message(e) }));
    return true;
  }
  if (msg?.type === "game") {
    addGame(msg.url, msg.again).then(reply, async (e) => {
      const deleted = message(e).includes(H.WAS_DELETED);
      await tell(false, deleted ? DELETED_SAID : message(e));
      reply({ ok: false, deleted, error: deleted ? DELETED_SAID : message(e) });
    });
    return true; // the reply comes later
  }
  // what Nexus knows of the page in front (the popup's line)
  if (msg?.type === "game-state") {
    H.settings()
      .then((cfg) => H.gameState(cfg, msg.url))
      .then((state) => reply({ state }), () => reply({ state: "" }));
    return true;
  }
  if (msg?.type === "send") {
    sendNow().then(reply);
    return true; // the reply comes later
  }
  if (msg?.type === "test") {
    H.settings()
      .then(H.test)
      .then((r) => reply({ ok: true, ...r }))
      .catch((e) => reply({ ok: false, error: message(e) }));
    return true;
  }
  if (msg?.type === "schedule") {
    H.settings()
      .then(H.schedule)
      .then(() => reply({ ok: true }));
    return true;
  }
  return false;
});

// Firefox closes the popup while it asks for permission, so the popup
// cannot carry on with the send. It leaves a note; the send happens here
// once the permission arrives (if the popup has not done it by then).
chrome.permissions.onAdded.addListener(async () => {
  await new Promise((r) => setTimeout(r, 600));
  const { pending_send } = await chrome.storage.local.get("pending_send");
  if (pending_send && Date.now() - pending_send < 120000) await sendNow();
});

// The right-click menu.
const MENUS = [
  // An image has several: the browser puts them in a "Hyrust companion" submenu.
  { id: "hyrust-image", title: "Send to Hyrust", contexts: ["image"] },
  { id: "hyrust-image-original", title: "Look up image, then send to Hyrust", contexts: ["image"] },
  { id: "hyrust-image-tags", title: "Ask for tags, then send to Hyrust", contexts: ["image"] },
  { id: "hyrust-image-search", title: "SauceNAO reverse image search", contexts: ["image"] },
  { id: "hyrust-video", title: "Send video to Hyrust", contexts: ["video"] },
  { id: "hyrust-link", title: "Send link to Hyrust", contexts: ["link"] },
  { id: "hyrust-page", title: "Send page to Hyrust", contexts: ["page"] },
  // Nexus, the game library: a game's page (F95zone, DLsite, itch.io, ...)
  { id: "hyrust-game-page", title: "Add this game to Nexus", contexts: ["page"] },
  { id: "hyrust-game-link", title: "Add linked game to Nexus", contexts: ["link"] },
];

// A game's page to Nexus. The site's cookies go first (when the companion
// sends that site's), so Hyrust can read pages that need a sign-in.
const DELETED_SAID = "You marked this game as bad when you deleted it from Nexus, so it was not added. To add it anyway, open the companion's popup on its page and press \"add this game anyway\".";
async function addGame(url, again) {
  const cfg = await H.settings();
  try {
    await H.send(cfg);
  } catch {
    // no cookies to send, or not allowed yet: the page may still be open to all
  }
  const r = await H.addGame(cfg, url, again);
  const said = r.existed ? `Already in Nexus: ${r.game.title}` : "Added to Nexus. Hyrust is reading the page for its title, pictures, tags and downloads.";
  await tell(true, said, "hyrust-game-" + r.game.id);
  return { ok: true, text: said };
}

function makeMenus() {
  chrome.contextMenus.removeAll(() => {
    for (const m of MENUS) chrome.contextMenus.create(m, () => void chrome.runtime.lastError);
  });
}
chrome.runtime.onInstalled.addListener(makeMenus);
chrome.runtime.onStartup.addListener(makeMenus);

// Say how a send went: a notification, a mark on the icon, and a line the
// popup shows. The same `id` replaces the earlier notification.
async function tell(ok, text, id) {
  await chrome.storage.local.set({ last_web: { ok, text, at: Date.now() } });
  try {
    chrome.action.setBadgeBackgroundColor({ color: ok ? "#2f9e62" : "#d6336c" });
    chrome.action.setBadgeText({ text: ok ? "✓" : "!" });
    setTimeout(() => chrome.action.setBadgeText({ text: "" }), 6000);
    chrome.notifications.create(id || "hyrust-" + Date.now(), { type: "basic", iconUrl: "icon.png", title: ok ? "Hyrust" : "Hyrust: not sent", message: text });
  } catch {
    // the line in the popup is still there
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const plural = (n, one, many) => (n === 1 ? `1 ${one}` : `${n} ${many}`);

// Wait for a job to end, for at most `secs`. Null if it has not by then.
async function finished(cfg, id, secs) {
  const until = Date.now() + secs * 1000;
  while (Date.now() < until) {
    await sleep(1500);
    await chrome.runtime.getPlatformInfo(); // keeps a service worker awake while it waits
    const j = await H.job(cfg, id);
    if (["done", "failed", "cancelled", "canceled"].includes(String(j.state).toLowerCase())) return j;
  }
  return null;
}

// How long between two post pages the extension opens itself, and how
// many it opens for one send: as slow as Hyrust's own downloaders.
const FOLLOW_GAP_MS = 1500;
const FOLLOW_MOST = 120;
// How many files the browser downloads itself for one send, when the
// server was refused them.
const RESCUE_MOST = 60;

// The files of a finished job that the server was refused (401, 403: a
// login, or a site that keeps its files to its own pages): downloaded by
// the browser instead and uploaded, keeping their address and page.
// First as the extension (any site it may read), then from inside the
// page (its login, its container, its referer). Gives how many it saved.
async function rescue(cfg, jobId, ctx) {
  if (!ctx) return 0;
  const list = await H.items(cfg, jobId).catch(() => []);
  const refused = list.filter((i) => String(i.status) === "failed" && /^http (401|403)\b/i.test(String(i.note || ""))).slice(0, RESCUE_MOST);
  let saved = 0;
  for (const item of refused) {
    const url = item.source;
    let bytes = null;
    try {
      const res = await fetch(url, { credentials: "include" });
      const type = res.headers.get("content-type") || "";
      if (res.ok && /^(image|video)\//.test(type)) bytes = await res.arrayBuffer();
    } catch {
      // not allowed from here: try the page
    }
    if (!bytes && ctx.tabId != null) {
      try {
        const got = await chrome.scripting.executeScript({ target: { tabId: ctx.tabId }, func: H.fetchInPage, args: [url] });
        const b64 = got?.[0]?.result;
        if (b64) bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      } catch {
        // the page has gone, or may not read it either
      }
    }
    if (!bytes) continue;
    try {
      const up = await H.upload(cfg, bytes, url, ctx.page, ctx.tags);
      if (up?.result) saved++;
    } catch {
      // Hyrust would not take it (not a picture after all)
    }
  }
  return saved;
}

// Tell what became of a send: at once when Hyrust already knows the
// answer, otherwise when its download is done. `ctx` (the tab, page and
// tags) lets files the server was refused be downloaded by the browser.
async function report(cfg, r, ctx) {
  const id = "hyrust-job-" + r.job.id;
  if (r.mode === "gallery") return tell(true, "Sent the page: Hyrust's downloader goes through it.", id);
  if (r.mode === "images" && r.known >= r.count) {
    return tell(true, r.count === 1 ? "Already in Hyrust: skipped." : `All ${r.count} are already in Hyrust: skipped.`, id);
  }
  if (r.count === 1) {
    // one file: wait a little and say how it ended
    // asking SauceNAO first takes a while longer
    const j = await finished(cfg, r.job.id, r.sought ? 120 : 30).catch(() => null);
    if (!j) {
      if (r.sought) return tell(true, "Sent: Hyrust is still looking for the original.", id);
      return tell(true, r.mode === "post" ? "Sent the post: Hyrust is fetching the original with its tags." : "Sent: Hyrust is still downloading it.", id);
    }
    const item = await H.firstItem(cfg, r.job.id).catch(() => null);
    const note = item?.note || j.error || "";
    // the site would not give Hyrust the post, so it took the file shown here
    const shown = note.includes("taking what the browser showed instead");
    // a lookup was asked for: either a match was taken, or the note says why not
    const found = note.match(/the original, found by ([^:]+): (\S+)/);
    const why = r.sought && !found ? note.match(/no original: (.*)$/)?.[1] || "" : "";
    const source = (j.params?.tags || []).find((t) => t.startsWith("source:"));
    const unfound = why ? ` No original: ${why}.` + (source ? ` Tagged ${source}.` : "") : "";
    if (j.files >= 1) {
      if (found) return tell(true, `Added to Hyrust: the original from ${H.siteOf(found[2]) || "its own site"}, found by ${found[1]}, with its tags.`, id);
      if (shown) return tell(true, "Added to Hyrust as shown here: the site would not give Hyrust the post itself, so it has no post tags." + unfound, id);
      return tell(true, (r.mode === "post" ? "Added to Hyrust, with the post's tags." : why ? "Added to Hyrust as shown here." : "Added to Hyrust.") + unfound, id);
    }
    if (j.failed >= 1 && (await rescue(cfg, r.job.id, ctx)) >= 1) return tell(true, "Added to Hyrust: the server was refused it, so the browser downloaded it.", id);
    if (j.failed >= 1 || String(j.state).toLowerCase() === "failed") return tell(false, "Hyrust could not download it" + (note && !shown ? `: ${note}` : "."), id);
    if (shown || note.startsWith("already in db")) return tell(true, "Already in Hyrust: skipped.", id);
    return tell(true, "Skipped" + (note ? `: ${note}` : "."), id);
  }
  await tell(true, `Sent ${r.count} files to Hyrust` + (r.known ? ` (${r.known} already there).` : "."), id);
  const j = await finished(cfg, r.job.id, 600).catch(() => null);
  if (!j) return;
  const saved = j.failed ? await rescue(cfg, r.job.id, ctx) : 0;
  const parts = [plural(j.files + saved, "new file", "new files")];
  if (saved) parts.push(`${saved} of them downloaded by the browser`);
  if (j.skipped) parts.push(`${j.skipped} already in Hyrust: skipped`);
  if (j.failed - saved > 0) parts.push(`${j.failed - saved} failed`);
  return tell(j.failed - saved <= 0, parts.join(", ") + ".", id);
}

// Ask, in the page, which tags the image is to get: a list, or null when
// the question was cancelled. The last answer is offered again.
async function askTags(tab) {
  const { last_asked_tags = "" } = await chrome.storage.local.get("last_asked_tags");
  let got;
  try {
    got = await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      func: (before) => prompt("Tags for this image in Hyrust, separated by commas:", before),
      args: [last_asked_tags],
    });
  } catch {
    throw new Error("this page does not let the extension ask for tags: use \"Send to Hyrust\" and tag it there");
  }
  const answer = got?.[0]?.result;
  if (answer === null || answer === undefined) return null;
  const tags = H.tagList(answer);
  await chrome.storage.local.set({ last_asked_tags: tags.join(", ") });
  return tags;
}

// A page: what Hyrust reads itself goes to it whole; otherwise its
// pictures, each thumbnail's post page either left to Hyrust's
// downloaders (when it reads them, keeping their tags) or opened here,
// slowly, for its largest picture.
async function pageImages(cfg, tab, page) {
  let items = [];
  try {
    const got = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: H.collectPage });
    items = got?.[0]?.result || [];
  } catch {
    // a page the browser keeps extensions out of
    return [];
  }
  const links = [...new Set(items.filter((i) => i.link).map((i) => i.link))];
  // a server older than this answers nothing: every link counts as unknown
  const kinds = links.length ? await H.plan(cfg, links).catch(() => []) : [];
  const known = new Map(links.map((l, i) => [l, kinds[i]]));
  // the post pages Hyrust does not read, on this site: opened here
  const origin = new URL(page).origin;
  const follow = links.filter((l) => !known.get(l) && new URL(l).origin === origin).slice(0, FOLLOW_MOST);
  const found = new Map();
  if (follow.length) {
    await tell(true, `Opening ${plural(follow.length, "post", "posts")} on this page for their full-size pictures: about ${Math.ceil((follow.length * FOLLOW_GAP_MS) / 60000)} min.`, "hyrust-follow");
    // a few at a time, so the browser does not put this to sleep midway
    for (let i = 0; i < follow.length; i += 8) {
      const part = follow.slice(i, i + 8);
      try {
        const got = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: H.followPosts, args: [part, FOLLOW_GAP_MS] });
        (got?.[0]?.result || []).forEach((img, k) => img && found.set(part[k], img));
      } catch {
        break; // the tab went away
      }
      await sleep(FOLLOW_GAP_MS);
    }
  }
  const out = [];
  for (const it of items) {
    if (!it.link) out.push(it.image);
    else if (known.get(it.link) === "post" || known.get(it.link) === "file") out.push(it.link);
    else out.push(found.get(it.link) || it.image);
  }
  return [...new Set(out)];
}

async function clicked(info, tab) {
  // the right to read any site, asked now while this is a click (a later
  // ask is refused): for files the browser downloads when the server
  // could not
  const reading = info.menuItemId === "hyrust-page" ? chrome.permissions.request({ origins: ["<all_urls>"] }).catch(() => false) : Promise.resolve(false);
  try {
    const cfg = await H.settings();
    await reading;
    const ctx = { tabId: tab?.id, page: info.pageUrl || tab?.url || null, tags: H.tagList(cfg.send_tags) };
    let body;
    const extra = {};
    if (info.menuItemId === "hyrust-game-page" || info.menuItemId === "hyrust-game-link") {
      try {
        await addGame(info.menuItemId === "hyrust-game-link" ? info.linkUrl : info.pageUrl || tab?.url);
      } catch (e) {
        if (!message(e).includes(H.WAS_DELETED)) throw e;
        await tell(false, DELETED_SAID);
      }
      return;
    }
    if (info.menuItemId === "hyrust-image-search") {
      // only a look: SauceNAO's own page, in a new tab beside this one
      const image = H.bestImage(info.srcUrl || "");
      if (!image) throw new Error("this one has no web address to search for (the page draws it itself)");
      await chrome.tabs.create({ url: "https://saucenao.com/search.php?url=" + encodeURIComponent(image), index: tab ? tab.index + 1 : undefined });
      return;
    }
    if (["hyrust-image", "hyrust-image-original", "hyrust-image-tags", "hyrust-video"].includes(info.menuItemId)) {
      if (!H.bestImage(info.srcUrl || "")) throw new Error("this one has no web address to download from (the page draws it itself)");
      if (info.menuItemId === "hyrust-image-original") extra.findOriginal = true;
      if (info.menuItemId === "hyrust-image-tags") {
        extra.tags = await askTags(tab);
        if (extra.tags === null) return; // cancelled
      }
      body = { page: info.pageUrl || tab?.url || null, link: info.linkUrl || null, images: [info.srcUrl], title: tab?.title || null };
    } else if (info.menuItemId === "hyrust-link") {
      body = { page: info.linkUrl, images: [info.linkUrl], whole_page: true };
    } else if (info.menuItemId === "hyrust-page") {
      const page = info.pageUrl || tab?.url || null;
      // a page Hyrust reads itself (a gallery or a post it has a downloader for)
      const [kind] = page ? await H.plan(cfg, [page]).catch(() => [null]) : [null];
      const images = kind === "gallery" || kind === "post" || !page ? [] : await pageImages(cfg, tab, page);
      body = { page, images, whole_page: true, title: tab?.title || null };
    } else {
      return;
    }
    if (extra.tags) ctx.tags = [...new Set([...ctx.tags, ...extra.tags])];
    await report(cfg, await H.sendWeb(cfg, body, extra), ctx);
  } catch (e) {
    await tell(false, message(e));
  }
}
chrome.contextMenus.onClicked.addListener(clicked);
globalThis.HyrustMenu = { clicked };

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "hyrust-send") void sendNow();
});


// ---- Vellum: the stories ----------------------------------------------------
//
// What the save button on a story page (vellum.js) asks for. The story goes
// to Hyrust's Vellum with the companion's address and key; the button is the
// old Vellum extension's, its answers the same shape as old Vellum's server
// gave. Nothing here logs story text.

/** ArrayBuffer -> base64, in pieces so a large file cannot pass the argument limit. */
function vellumB64(buf) {
  const bytes = new Uint8Array(buf);
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

async function vellumSettings() {
  const cfg = await H.settings();
  const problem = H.validate(cfg, false);
  if (problem) throw new Error(problem + " (click the Hyrust companion icon)");
  return cfg;
}

// FurAffinity's picture host answers an <img> load and refuses every fetch
// (403), so its avatars and story files are taken from the page's own loads:
// filterResponseData passes each response through and keeps a copy. Firefox
// only; elsewhere the fetch routes are the only ones (as in old Vellum).
// The copies live while the background does: Firefox's MV3 background
// sleeps when idle, so a page loaded long before the press may have to be
// loaded again (the button's capture asks for the picture once more).
const VELLUM_STORES = {
  image: { map: new Map(), keep: 12, maxBytes: 2 * 1024 * 1024, urls: ["*://a.furaffinity.net/*"], types: ["image"] },
  file: { map: new Map(), keep: 2, maxBytes: 48 * 1024 * 1024, urls: ["*://d.furaffinity.net/art/*", "*://d.furaffinity.net/download/*"], types: ["xmlhttprequest", "sub_frame", "object", "other"] },
};
const vellumTypes = new Map();

function vellumFileName(url) {
  try {
    return decodeURIComponent(new URL(url).pathname.split("/").pop() || "").toLowerCase();
  } catch {
    return "";
  }
}

function vellumKeep(kind, url, chunks) {
  const store = VELLUM_STORES[kind];
  let total = 0;
  for (const c of chunks) total += c.length;
  if (!total || total > store.maxBytes) return;
  const all = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.length;
  }
  store.map.set(url, { b64: vellumB64(all.buffer), mime: vellumTypes.get(url) || "", bytes: total });
  vellumTypes.delete(url);
  while (store.map.size > store.keep) store.map.delete(store.map.keys().next().value);
}

const vellumCapturing = (() => {
  const wr = typeof browser !== "undefined" && browser.webRequest;
  if (!wr || !wr.filterResponseData) return false;
  try {
    for (const [kind, store] of Object.entries(VELLUM_STORES)) {
      const spec = { urls: store.urls, types: store.types };
      wr.onHeadersReceived.addListener(
        (d) => {
          const ct = (d.responseHeaders || []).find((h) => h.name.toLowerCase() === "content-type");
          if (ct) vellumTypes.set(d.url, ct.value || "");
        },
        spec,
        ["responseHeaders"],
      );
      wr.onBeforeRequest.addListener(
        (d) => {
          const filter = wr.filterResponseData(d.requestId);
          const chunks = [];
          let over = false;
          let held = 0;
          filter.ondata = (e) => {
            // passed on first and always: the page is waiting for these bytes
            filter.write(e.data);
            if (over) return;
            held += e.data.byteLength;
            if (held > store.maxBytes) {
              over = true;
              chunks.length = 0;
              return;
            }
            chunks.push(new Uint8Array(e.data));
          };
          filter.onstop = () => {
            filter.disconnect();
            if (!over) vellumKeep(kind, d.url, chunks);
          };
          filter.onerror = () => {};
          return {};
        },
        spec,
        ["blocking"],
      );
    }
    return true;
  } catch {
    // the permission was not granted: no capture
    return false;
  }
})();

const VELLUM = {
  async config() {
    const cfg = await H.settings();
    return { ok: true, configured: !H.validate(cfg, false) };
  },

  async exists({ url, ckey }) {
    const cfg = await vellumSettings();
    return H.call(cfg, `/vellum/exists?url=${encodeURIComponent(url)}&ckey=${encodeURIComponent(ckey || "")}`);
  },

  async save({ payload }) {
    const cfg = await vellumSettings();
    const r = await H.call(cfg, "/vellum/save", { method: "POST", body: JSON.stringify(payload) });
    const said = r.updated ? `Vellum: brought up to date (${plural(r.chapters, "chapter", "chapters")}).` : `Saved to Vellum (${plural(r.chapters, "chapter", "chapters")}).`;
    await chrome.storage.local.set({ last_web: { ok: true, text: said, at: Date.now() } });
    return r;
  },

  /** A story file the reader downloaded, as the story's text. */
  async importFile({ id, file_b64, file_mime, file_name }) {
    const cfg = await vellumSettings();
    return H.call(cfg, `/vellum/stories/${encodeURIComponent(id)}/file`, { method: "PUT", body: JSON.stringify({ file_b64, file_mime, file_name }) });
  },

  /** A page's text in the signed-in session (the AO3 author's page, for their icon). */
  async fetchText({ url }) {
    const res = await fetch(url, { credentials: "include" });
    if (!res.ok) return { ok: false, status: res.status };
    const text = await res.text();
    return { ok: true, status: res.status, length: text.length, text };
  },

  /** A file's bytes as base64: avatars and story files. */
  async fetchBinary({ url }) {
    const res = await fetch(url, { credentials: "include" });
    if (!res.ok) return { ok: false, status: res.status };
    const buf = await res.arrayBuffer();
    return { ok: true, status: res.status, mime: res.headers.get("content-type") || "", bytes: buf.byteLength, b64: vellumB64(buf) };
  },

  /** Bytes kept from a load the page itself made (FurAffinity). */
  async captured({ url, kind = "image" }) {
    const store = VELLUM_STORES[kind] || VELLUM_STORES.image;
    let hit = store.map.get(url);
    if (!hit) {
      // the viewer and the download link name the same file by different paths
      const want = vellumFileName(url);
      if (want) {
        for (const [key, value] of store.map) {
          if (vellumFileName(key) === want) {
            hit = value;
            break;
          }
        }
      }
    }
    return hit ? { ok: true, b64: hit.b64, mime: hit.mime, bytes: hit.bytes } : { ok: false, armed: vellumCapturing, held: store.map.size };
  },
};
