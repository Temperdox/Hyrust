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

  async function cookiesOf(domain) {
    // Firefox with first-party isolation wants the first-party domain named
    // (null: any); Chromium refuses the unknown key.
    if (typeof browser !== "undefined") {
      try {
        return await chrome.cookies.getAll({ domain, firstPartyDomain: null });
      } catch {
        // an older or stricter build: fall through
      }
    }
    return chrome.cookies.getAll({ domain });
  }

  // Every cookie of every listed site, in the daemon's shape.
  async function collect(cfg) {
    const out = [];
    const seen = new Set();
    for (const d of domainList(cfg.domains)) {
      for (const c of await cookiesOf(d)) {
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
      if (u.hostname === "pbs.twimg.com" && u.pathname.startsWith("/media/")) {
        const dot = u.pathname.lastIndexOf(".");
        if (dot > 0 && !u.searchParams.get("format")) {
          u.searchParams.set("format", u.pathname.slice(dot + 1));
          u.pathname = u.pathname.slice(0, dot);
        }
        u.searchParams.set("name", "orig");
      }
      return u.href;
    } catch {
      return null;
    }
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

  root.Hyrust = { DEFAULTS, settings, domainList, siteOf, serverOrigin, neededOrigins, validate, collect, test, send, schedule, tagList, bestImage, collectImages, sendWeb, job, firstItem, serverBase };
})(globalThis);
