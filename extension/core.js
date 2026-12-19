// Hyrust companion, shared by the background script and the popup: the
// settings, which cookies to read, and the one request that sends them.
// Plain script (no modules), so the same file loads in a Chromium service
// worker (importScripts), a Firefox background page and the popup.

(function (root) {
  const DEFAULTS = { server: "", key: "", domains: "pixiv.net\nfanbox.cc", every_hours: 0, send_tags: "" };

  async function settings() {
    return { ...DEFAULTS, ...(await chrome.storage.local.get(DEFAULTS)) };
  }

  // "https://www.pixiv.net/en/" or ".pixiv.net" -> "pixiv.net"
  function domainList(text) {
    const out = [];
    for (let d of String(text).split(/[\s,]+/)) {
      d = d.trim().toLowerCase();
      if (!d) continue;
      d = d.replace(/^[a-z]+:\/\//, "").replace(/[/:?#].*$/, "").replace(/^\*?\./, "").replace(/^www\./, "");
      if (d && /^[a-z0-9.-]+$/.test(d) && !out.includes(d)) out.push(d);
    }
    return out;
  }

  // The site a page belongs to, as a domain to list: its host without www.
  function siteOf(url) {
    try {
      const u = new URL(url);
      if (u.protocol !== "http:" && u.protocol !== "https:") return null;
      return u.hostname.replace(/^www\./, "").toLowerCase();
    } catch {
      return null;
    }
  }

  // A match pattern has no port: http://nas:8787 -> http://nas/*
  function serverOrigin(server) {
    try {
      const u = new URL(server);
      if (u.protocol !== "http:" && u.protocol !== "https:") return null;
      return `${u.protocol}//${u.hostname}/*`;
    } catch {
      return null;
    }
  }

  // The address as the API wants it: an address copied from the web app
  // ("https://host/#", "http://host:8787/index.html?x") is cut back to
  // where Hyrust is, keeping a path it may be served under.
  function serverBase(server) {
    try {
      const u = new URL(String(server).trim());
      if (u.protocol !== "http:" && u.protocol !== "https:") return null;
      const path = u.pathname.replace(/\/(index\.html)?$/, "").replace(/\/api(\/v1)?$/, "");
      return u.origin + path;
    } catch {
      return null;
    }
  }

  // What the browser must allow: the listed sites' cookies and the server.
  function neededOrigins(cfg, withSites = true) {
    const out = [];
    if (withSites) for (const d of domainList(cfg.domains)) out.push(`*://*.${d}/*`);
    const s = serverOrigin(cfg.server);
    if (s) out.push(s);
    return out;
  }

  function validate(cfg, withSites = true) {
    if (!cfg.server) return "enter the Hyrust address";
    if (!serverOrigin(cfg.server)) return "the Hyrust address is not a web address (http://your-server:8787)";
    if (!cfg.key) return "enter an access key";
    if (withSites && domainList(cfg.domains).length === 0) return "list at least one site";
    return null;
  }

  async function cookiesOf(domain, storeId) {
    const where = storeId ? { domain, storeId } : { domain };
    // Firefox with first-party isolation wants the first-party domain named
    // (null: any); Chromium refuses the unknown key.
    if (typeof browser !== "undefined") {
      try {
        return await chrome.cookies.getAll({ ...where, firstPartyDomain: null });
      } catch {
        // an older or stricter build: fall through
      }
    }
    return chrome.cookies.getAll(where);
  }

  // A site's cookies from the cookie store its login is in. Firefox keeps
  // one store per container (Multi-Account Containers, or an extension that
  // opens a site in one, such as a VPN router), and asking without a store
  // gives the default one only: a login made in a container was never
  // sent. Each store is asked; the one holding the most of the site's
  // cookies is the one in use.
  async function siteCookies(domain) {
    let stores = [];
    try {
      stores = (await chrome.cookies.getAllCookieStores()).map((s) => s.id);
    } catch {
      // no stores to ask: the default one
    }
    // Firefox lists a container's store only while it has a tab open; its
    // ids are firefox-container-<n>, so the first few are asked as well (an
    // unknown one is refused and skipped)
    if (typeof browser !== "undefined") {
      for (let n = 1; n <= 40; n++) if (!stores.includes(`firefox-container-${n}`)) stores.push(`firefox-container-${n}`);
    }
    if (stores.length < 2) return cookiesOf(domain);
    let best = [];
    for (const id of stores) {
      let got = [];
      try {
        got = await cookiesOf(domain, id);
      } catch {
        continue;
      }
      if (got.length > best.length) best = got;
    }
    return best;
  }

  // Every cookie of every listed site, in the daemon's shape.
  async function collect(cfg) {
    const out = [];
    const seen = new Set();
    for (const d of domainList(cfg.domains)) {
      for (const c of await siteCookies(d)) {
        const domain = c.domain.replace(/^\./, "");
        const id = `${domain}\n${c.path}\n${c.name}`;
        if (seen.has(id)) continue;
        seen.add(id);
        out.push({
          domain,
          name: c.name,
          value: c.value,
          path: c.path || "/",
          expires_ms: c.session || !c.expirationDate ? null : Math.round(c.expirationDate * 1000),
          secure: !!c.secure,
          http_only: !!c.httpOnly,
        });
      }
    }
    return out;
  }

  async function call(cfg, path, init = {}) {
    const base = serverBase(cfg.server);
    if (!base) throw new Error("the Hyrust address is not a web address (http://your-server:8787)");
    let res;
    try {
      res = await fetch(`${base}/api/v1${path}`, {
        ...init,
        headers: { "Content-Type": "application/json", "Hyrust-Access-Key": cfg.key, ...(init.headers || {}) },
      });
    } catch {
      throw new Error(`could not reach Hyrust at ${base}`);
    }
    if (!res.ok) {
      let msg = `${res.status} ${res.statusText}`.trim();
      try {
        const j = await res.json();
        if (j.error) msg = j.error;
      } catch {
        // keep the status
      }
      throw new Error(msg);
    }
    return res.json();
  }

  // Is the server there, and may this key manage cookies?
  async function test(cfg) {
    const problem = validate(cfg, false);
    if (problem) throw new Error(problem);
    const net = await call(cfg, "/network");
    return { cookies: Array.isArray(net.cookies) ? net.cookies.length : 0 };
  }

  // Send a fresh snapshot: the daemon replaces its cookies for these sites.
  async function send(cfg) {
    const problem = validate(cfg);
    if (problem) throw new Error(problem);
    const origins = neededOrigins(cfg);
    if (!(await chrome.permissions.contains({ origins }))) {
      throw new Error("the browser has not allowed reading those sites' cookies yet: open the companion and press send");
    }
    const cookies = await collect(cfg);
    const sites = domainList(cfg.domains);
    const empty = sites.filter((d) => !cookies.some((c) => c.domain === d || c.domain.endsWith("." + d)));
    if (cookies.length === 0) throw new Error(`this browser has no cookies for ${sites.join(", ")}: log in there first`);
    const stored = await call(cfg, "/network/cookies", { method: "POST", body: JSON.stringify({ cookies, replace_domains: true }) });
    const at = Date.now();
    await chrome.storage.local.set({ last_sent_ms: at, last_count: cookies.length, last_error: null });
    return { sent: cookies.length, stored: Array.isArray(stored) ? stored.length : cookies.length, empty, at };
  }

  function tagList(text) {
    return String(text || "")
      .split(",")
      .map((t) => t.trim())
      .filter((t, i, a) => t && a.indexOf(t) === i);
  }

  // The best address of an image: sites that serve a small copy by default
  // are asked for the original.
  function bestImage(url) {
    try {
      const u = new URL(url);
      if (u.protocol !== "http:" && u.protocol !== "https:") return null;
      const host = u.hostname;
      if (host === "pbs.twimg.com" && u.pathname.startsWith("/media/")) {
        const dot = u.pathname.lastIndexOf(".");
        if (dot > 0 && !u.searchParams.get("format")) {
          u.searchParams.set("format", u.pathname.slice(dot + 1));
          u.pathname = u.pathname.slice(0, dot);
        }
        u.searchParams.set("name", "orig");
      } else if (host === "preview.redd.it" || host === "external-preview.redd.it") {
        // Reddit's resized copy: the upload itself is on i.redd.it
        if (host === "preview.redd.it") {
          u.hostname = "i.redd.it";
          u.search = "";
        }
      } else if (host === "i.imgur.com") {
        // a thumbnail is the id with a size letter after it (s, b, t, m, l, h)
        const m = u.pathname.match(/^\/([A-Za-z0-9]{7})[sbtmlh](\.[a-z0-9]+)$/);
        if (m) u.pathname = `/${m[1]}${m[2]}`;
      } else if (host === "media.discordapp.net" && u.pathname.startsWith("/attachments/")) {
        // the resizing proxy: the attachment itself, its signature kept
        u.hostname = "cdn.discordapp.com";
        for (const k of ["width", "height", "format", "quality"]) u.searchParams.delete(k);
      } else if (host === "upload.wikimedia.org" && u.pathname.includes("/thumb/")) {
        // .../thumb/a/ab/Name.jpg/220px-Name.jpg -> .../a/ab/Name.jpg
        u.pathname = u.pathname.replace("/thumb/", "/").replace(/\/[^/]+$/, "");
      } else if (host === "cdn.bsky.app") {
        u.pathname = u.pathname.replace("/img/feed_thumbnail/", "/img/feed_fullsize/").replace("/img/avatar_thumbnail/", "/img/avatar/");
      }
      return u.href;
    } catch {
      return null;
    }
  }

  // Runs in the page (it is injected, so it stands alone): what a person
  // would call the page's pictures, each as { image, link }. `image` is
  // the largest address the page gives for it (its srcset, or the
  // attributes a lazy page keeps it in until it is scrolled to); `link` is
  // the page a thumbnail leads to, when it leads to a page and not to the
  // file itself (then that file is the image). Icons and avatars (under
  // 200 px, or under 60 px for a thumbnail) are left out.
  function collectPage() {
    const items = [];
    const seen = new Set();
    const abs = (u) => {
      try {
        const url = new URL(u, document.baseURI);
        return url.protocol === "http:" || url.protocol === "https:" ? url.href : null;
      } catch {
        return null;
      }
    };
    const file = /\.(png|jpe?g|gif|webp|avif|bmp|jxl|webm|mp4|mov)(\?|#|$)/i;
    const largest = (set) => {
      let best = null;
      let width = 0;
      for (const part of (set || "").split(",")) {
        const [u, d] = part.trim().split(/\s+/);
        const w = d ? parseFloat(d) * (d.endsWith("x") ? 1000 : 1) : 1;
        if (u && w > width) {
          width = w;
          best = u;
        }
      }
      return best;
    };
    const LAZY = ["data-full", "data-fullsrc", "data-full-src", "data-large", "data-large-file", "data-orig-file", "data-original", "data-hi-res", "data-zoom-src", "data-src", "data-lazy-src", "data-lazy", "data-srcset", "data-lazy-srcset"];
    const here = location.href.split("#")[0];
    const add = (image, link) => {
      const key = link || image;
      if (!image || seen.has(key)) return;
      seen.add(key);
      items.push(link ? { image, link } : { image });
    };
    for (const img of document.querySelectorAll("img")) {
      let lazy = null;
      for (const a of LAZY) {
        const v = img.getAttribute(a);
        if (v) {
          lazy = a.endsWith("srcset") ? largest(v) : v;
          if (lazy) break;
        }
      }
      const fromSet = largest(img.getAttribute("srcset")) || largest(img.closest("picture")?.querySelector("source[srcset]")?.getAttribute("srcset"));
      const image = abs(lazy || fromSet || img.currentSrc || img.src);
      if (!image || image.startsWith("data:")) continue;
      // how big it is (or will be, when not loaded yet)
      const w = img.naturalWidth || parseInt(img.getAttribute("width") || "0", 10) || img.clientWidth;
      const h = img.naturalHeight || parseInt(img.getAttribute("height") || "0", 10) || img.clientHeight;
      const unknown = !img.complete || (!w && !h);
      const a = img.closest("a[href]");
      const href = a ? abs(a.getAttribute("href")) : null;
      if (href && file.test(href)) {
        add(href);
        continue;
      }
      const thumbnail = href && href.split("#")[0] !== here && !href.startsWith("javascript:");
      const least = thumbnail ? 60 : 200;
      if (!unknown && (w < least || h < least)) continue;
      if (unknown && !lazy && !thumbnail) continue;
      add(image, thumbnail ? href : null);
    }
    for (const v of document.querySelectorAll("video")) {
      const src = abs(v.currentSrc || v.src || v.querySelector("source[src]")?.getAttribute("src") || "");
      if (src && !src.startsWith("blob:")) add(src);
    }
    return items.slice(0, 500);
  }

  // Runs in the page: for each of `links` (pages on this site a thumbnail
  // leads to), fetch the page as the browser would (its login, its
  // container) and find its largest picture: a link to an image file, the
  // largest image (by its srcset or its size), or the page's own preview
  // (og:image). One page at a time, `gap` ms apart. Gives image or null
  // for each, in order.
  async function followPosts(links, gap) {
    const file = /\.(png|jpe?g|gif|webp|avif|bmp|jxl|webm|mp4|mov)(\?|#|$)/i;
    const out = [];
    for (let i = 0; i < links.length; i++) {
      if (i > 0) await new Promise((r) => setTimeout(r, gap));
      try {
        const link = links[i];
        if (new URL(link).origin !== location.origin) {
          out.push(null);
          continue;
        }
        const res = await fetch(link, { credentials: "include" });
        if (!res.ok || !(res.headers.get("content-type") || "").includes("html")) {
          out.push(null);
          continue;
        }
        const doc = new DOMParser().parseFromString(await res.text(), "text/html");
        const abs = (u) => {
          try {
            return new URL(u, link).href;
          } catch {
            return null;
          }
        };
        let best = null;
        let size = 0;
        const offer = (u, s) => {
          const url = u && abs(u);
          if (url && /^https?:/.test(url) && s > size) {
            best = url;
            size = s;
          }
        };
        // a link straight to an image file: the full-size one, most often
        for (const a of doc.querySelectorAll("a[href]")) {
          const href = a.getAttribute("href");
          if (href && file.test(href)) offer(href, a.querySelector("img") ? 4e6 : 3e6);
        }
        for (const img of doc.querySelectorAll("img")) {
          const set = img.getAttribute("srcset") || img.getAttribute("data-srcset") || "";
          let su = null;
          let sw = 0;
          for (const part of set.split(",")) {
            const [u, d] = part.trim().split(/\s+/);
            const wv = d && d.endsWith("w") ? parseInt(d, 10) : 0;
            if (u && wv > sw) {
              sw = wv;
              su = u;
            }
          }
          const w = parseInt(img.getAttribute("width") || "0", 10);
          const h = parseInt(img.getAttribute("height") || "0", 10);
          const area = sw ? sw * sw : w && h ? w * h : 0;
          const src = su || img.getAttribute("data-src") || img.getAttribute("data-original") || img.getAttribute("src");
          if (area >= 200 * 200) offer(src, Math.min(area, 2.9e6));
        }
        const og = doc.querySelector('meta[property="og:image"], meta[name="twitter:image"]')?.getAttribute("content");
        if (og) offer(og, 1);
        out.push(best);
      } catch {
        out.push(null);
      }
    }
    return out;
  }

  // Runs in the page: a file fetched as the page would (its login, its
  // referer), as base64, for one the server was refused. Null if the page
  // may not read it (another site that does not allow it).
  async function fetchInPage(url) {
    try {
      const res = await fetch(url, { credentials: "include" });
      if (!res.ok) return null;
      const buf = new Uint8Array(await res.arrayBuffer());
      let bin = "";
      for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode.apply(null, buf.subarray(i, i + 0x8000));
      return btoa(bin);
    } catch {
      return null;
    }
  }

  // Which of `urls` Hyrust reads itself (`gallery`, `post`, `file`, or null).
  async function plan(cfg, urls) {
    const kinds = [];
    for (let i = 0; i < urls.length; i += 500) {
      const r = await call(cfg, "/import/web/plan", { method: "POST", body: JSON.stringify({ urls: urls.slice(i, i + 500) }) });
      kinds.push(...r.kinds);
    }
    return kinds;
  }

  // A file the browser downloaded, into Hyrust, keeping where it came from.
  async function upload(cfg, bytes, url, page, tags) {
    const q = new URLSearchParams();
    for (const t of tags || []) q.append("tags", t);
    if (url) q.set("url", url);
    if (page) q.set("page", page);
    const base = serverBase(cfg.server);
    const res = await fetch(`${base}/api/v1/import/upload?${q}`, { method: "POST", headers: { "Hyrust-Access-Key": cfg.key }, body: bytes });
    if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
    return res.json();
  }

  // A job's items, all of them (up to 500).
  async function items(cfg, id) {
    const r = await call(cfg, `/jobs/${id}/items?limit=500`);
    return r.items || r;
  }

  // Runs in the page (it is injected, so it stands alone): the pictures
  // and videos a person would call the page's content. Small ones (icons,
  // avatars) are left out; a picture inside a link to an image file is
  // taken from the link, which is the full-size one.
  function collectImages() {
    const out = [];
    const add = (u) => {
      try {
        const url = new URL(u, document.baseURI);
        if ((url.protocol === "http:" || url.protocol === "https:") && !out.includes(url.href)) out.push(url.href);
      } catch {
        // not an address
      }
    };
    const file = /\.(png|jpe?g|gif|webp|avif|bmp|webm|mp4|mov)(\?|#|$)/i;
    for (const img of document.images) {
      if (img.naturalWidth < 200 || img.naturalHeight < 200) continue;
      const link = img.closest("a[href]");
      if (link && file.test(link.href)) {
        add(link.href);
        continue;
      }
      let best = img.currentSrc || img.src;
      let width = 0;
      for (const part of (img.getAttribute("srcset") || "").split(",")) {
        const [u, d] = part.trim().split(/\s+/);
        const w = d && d.endsWith("w") ? parseInt(d, 10) : 0;
        if (u && w > width) {
          width = w;
          best = u;
        }
      }
      if (best) add(best);
    }
    for (const v of document.querySelectorAll("video")) {
      if (v.currentSrc || v.src) add(v.currentSrc || v.src);
      for (const s of v.querySelectorAll("source[src]")) add(s.src);
    }
    return out.slice(0, 500);
  }

  // Send an image, a link or a page to Hyrust, which chooses how to fetch
  // it. Returns its answer: { mode, count, known, job }.
  // `extra`: `tags` on top of the settings' own, and `findOriginal` to
  // have Hyrust look the image's original up first.
  async function sendWeb(cfg, body, extra = {}) {
    const problem = validate(cfg, false);
    if (problem) throw new Error(problem + " (click the Hyrust companion icon)");
    body.images = (body.images || []).map(bestImage).filter(Boolean);
    body.tags = [...new Set([...tagList(cfg.send_tags), ...(extra.tags || [])])];
    // one image: Hyrust asks its lookup services where it comes from before taking it
    const seek = Boolean(extra.findOriginal) && !body.whole_page && body.images.length === 1;
    if (seek) body.find_original = true;
    const r = await call(cfg, "/import/web", { method: "POST", body: JSON.stringify(body) });
    r.sought = seek;
    return r;
  }

  // A game's page added to Hyrust's Nexus (the game library): the server
  // reads it for the title, pictures, tags and downloads. Returns
  // { game, existed, task }; `existed` when a game there has that page.
  // The page of a game you deleted from Nexus as a bad game is refused (the
  // error starts with WAS_DELETED) unless `again`. One deleted and not
  // marked bad is added like any other.
  const WAS_DELETED = "You marked this game as bad";
  async function addGame(cfg, url, again) {
    const problem = validate(cfg, false);
    if (problem) throw new Error(problem + " (click the Hyrust companion icon)");
    if (!/^https?:\/\//.test(url || "")) throw new Error("that is not a web page's address");
    return call(cfg, "/nexus/games/from-url", { method: "POST", body: JSON.stringify({ url, again: Boolean(again) }) });
  }

  // The sites Nexus knows games on: only their pages are asked about
  // without a press (gameState), so no other page's address is sent.
  function gameSite(url) {
    try {
      return /(^|\.)(f95zone\.to|dlsite\.com|itch\.io|tfgames\.site)$/i.test(new URL(url).hostname);
    } catch {
      return false;
    }
  }

  // What Nexus knows of a game's page: "have" (a game in the library),
  // "deleted" (a game you deleted as bad) or "" (neither, or it cannot be asked).
  async function gameState(cfg, url) {
    if (validate(cfg, false)) return "";
    const body = JSON.stringify([url]);
    const have = await call(cfg, "/nexus/games/have", { method: "POST", body });
    if (have.length) return "have";
    const deleted = await call(cfg, "/nexus/deleted/have", { method: "POST", body });
    return deleted.length ? "deleted" : "";
  }

  // A job as it stands, and (for a job of one item) that item's note.
  async function job(cfg, id) {
    return call(cfg, `/jobs/${id}`);
  }
  async function firstItem(cfg, id) {
    const r = await call(cfg, `/jobs/${id}/items?limit=1`);
    return (r.items || r)[0] || null;
  }

  async function schedule(cfg) {
    await chrome.alarms.clear("hyrust-send");
    if (cfg.every_hours > 0) chrome.alarms.create("hyrust-send", { periodInMinutes: cfg.every_hours * 60 });
  }

  root.Hyrust = { DEFAULTS, settings, domainList, siteOf, serverOrigin, neededOrigins, validate, collect, test, send, schedule, tagList, bestImage, collectImages, collectPage, followPosts, fetchInPage, plan, upload, items, sendWeb, addGame, WAS_DELETED, gameSite, gameState, job, firstItem, serverBase, call };
})(globalThis);
