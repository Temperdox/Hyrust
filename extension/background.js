// Hyrust companion: reads the browser's cookies for the domains the user
// listed and sends them to the daemon's cookie endpoint. The popup asks for
// a send; a periodic alarm (optional) keeps sessions fresh. Nothing is sent
// anywhere but the configured Hyrust server.

const DEFAULTS = { server: "", key: "", domains: "pixiv.net", every_hours: 0 };

export async function settings() {
  const s = await chrome.storage.local.get(DEFAULTS);
  return { ...DEFAULTS, ...s };
}

function domainList(text) {
  return text
    .split(/[\s,]+/)
    .map((d) => d.trim().replace(/^\./, "").toLowerCase())
    .filter(Boolean);
}

/// Origins the extension must be allowed to read cookies for, plus the
/// server it posts to.
export function neededOrigins(cfg) {
  const out = [];
  for (const d of domainList(cfg.domains)) out.push(`https://*.${d}/*`, `https://${d}/*`);
  if (cfg.server) {
    try {
      out.push(new URL(cfg.server).origin + "/*");
    } catch {
      // reported by validate()
    }
  }
  return out;
}

export async function ensurePermissions(cfg) {
  const origins = neededOrigins(cfg);
  if (origins.length === 0) return true;
  if (await chrome.permissions.contains({ origins })) return true;
  return chrome.permissions.request({ origins });
}

export function validate(cfg) {
  if (!cfg.server) return "set the Hyrust server address";
  try {
    new URL(cfg.server);
  } catch {
    return "the server address is not a url";
  }
  if (!cfg.key) return "set an access key with the cookies permission";
  if (domainList(cfg.domains).length === 0) return "list at least one domain";
  return null;
}

/// Collect cookies for every listed domain, in the daemon's shape.
export async function collect(cfg) {
  const out = [];
  for (const d of domainList(cfg.domains)) {
    const cookies = await chrome.cookies.getAll({ domain: d });
    for (const c of cookies) {
      out.push({
        domain: c.domain.replace(/^\./, ""),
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

/// Send a fresh snapshot: the daemon replaces its cookies for these domains.
export async function send(cfg) {
  const problem = validate(cfg);
  if (problem) throw new Error(problem);
  if (!(await ensurePermissions(cfg))) throw new Error("permission to read those sites' cookies was not granted");
  const cookies = await collect(cfg);
  const base = cfg.server.replace(/\/+$/, "");
  const res = await fetch(`${base}/api/v1/network/cookies`, {
    method: "POST",
    headers: { "Content-Type": "application/json", "Hyrust-Access-Key": cfg.key },
    body: JSON.stringify({ cookies, replace_domains: true }),
  });
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      const j = await res.json();
      if (j.error) msg = j.error;
    } catch {
      // keep the status text
    }
    throw new Error(msg);
  }
  const stored = await res.json();
  const at = Date.now();
  await chrome.storage.local.set({ last_sent_ms: at, last_count: cookies.length, last_error: null });
  return { sent: cookies.length, stored: stored.length, at };
}

export async function schedule(cfg) {
  await chrome.alarms?.clear("hyrust-send");
  if (cfg.every_hours > 0) {
    await chrome.alarms?.create("hyrust-send", { periodInMinutes: cfg.every_hours * 60 });
  }
}

chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
  if (msg?.type === "send") {
    settings()
      .then(send)
      .then((r) => reply({ ok: true, ...r }))
      .catch((e) => {
        chrome.storage.local.set({ last_error: String(e.message || e) });
        reply({ ok: false, error: String(e.message || e) });
      });
    return true; // async reply
  }
  if (msg?.type === "schedule") {
    settings()
      .then(schedule)
      .then(() => reply({ ok: true }));
    return true;
  }
  return false;
});

chrome.alarms?.onAlarm.addListener((alarm) => {
  if (alarm.name === "hyrust-send") {
    settings()
      .then(send)
      .catch((e) => chrome.storage.local.set({ last_error: String(e.message || e) }));
  }
});
