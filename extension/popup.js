const H = globalThis.Hyrust;
const $ = (id) => document.getElementById(id);

function show(text, kind = "muted") {
  const el = $("status");
  el.textContent = text;
  el.className = "status " + kind;
}

function form() {
  return {
    server: H.serverBase($("server").value) ?? $("server").value.trim(),
    key: $("key").value.trim(),
    domains: $("domains").value,
    every_hours: Number($("every").value),
    send_tags: H.tagList($("send_tags").value).join(", "),
  };
}

function busy(on) {
  for (const b of document.querySelectorAll("button")) b.disabled = on;
}

async function load() {
  const cfg = await H.settings();
  $("server").value = cfg.server;
  $("key").value = cfg.key;
  $("domains").value = cfg.domains;
  $("every").value = String(cfg.every_hours);
  $("send_tags").value = cfg.send_tags;
  const extra = await chrome.storage.local.get(["last_sent_ms", "last_count", "last_error", "last_web"]);
  if (extra.last_web) {
    $("web").textContent = `last right-click send, ${new Date(extra.last_web.at).toLocaleTimeString()}: ${extra.last_web.text}`;
    $("web").className = "status " + (extra.last_web.ok ? "muted" : "error");
  }
  if (extra.last_error) show(`last attempt failed: ${extra.last_error}`, "error");
  else if (extra.last_sent_ms) show(`last sent ${new Date(extra.last_sent_ms).toLocaleString()}: ${extra.last_count} cookies`);
  else show("log in to the sites in this browser, then press send");
  // offer the site in the current tab
  try {
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    const site = tab?.url ? H.siteOf(tab.url) : null;
    if (site && !H.domainList(cfg.domains).some((d) => site === d || site.endsWith("." + d))) {
      $("add").textContent = `add ${site}`;
      $("add").dataset.site = site;
      $("add").hidden = false;
    }
  } catch {
    // no tab to offer
  }
}

async function save(extra = {}) {
  const cfg = form();
  cfg.domains = H.domainList(cfg.domains).join("\n");
  $("server").value = cfg.server;
  await chrome.storage.local.set({ ...cfg, ...extra });
  await chrome.runtime.sendMessage({ type: "schedule" });
  return cfg;
}

// The browser only shows its permission question from inside the click
// itself, so it is asked first, before anything is awaited.
function ask(cfg, withSites) {
  const origins = H.neededOrigins(cfg, withSites);
  return origins.length ? chrome.permissions.request({ origins }) : Promise.resolve(true);
}

$("save").addEventListener("click", async () => {
  const cfg = await save();
  $("domains").value = cfg.domains;
  show("saved");
});

$("add").addEventListener("click", () => {
  const list = H.domainList($("domains").value + "\n" + $("add").dataset.site);
  $("domains").value = list.join("\n");
  $("add").hidden = true;
});

$("test").addEventListener("click", async () => {
  const cfg = form();
  const problem = H.validate(cfg, false);
  if (problem) return show(problem, "error");
  const asked = ask(cfg, false);
  busy(true);
  try {
    await save();
    if (!(await asked)) return show("the browser did not allow talking to that address", "error");
    show("checking…");
    const r = await chrome.runtime.sendMessage({ type: "test" });
    if (r?.ok) show(`connected: the key works, Hyrust holds ${r.cookies} cookies`, "ok");
    else show(r?.error ?? "failed", "error");
  } finally {
    busy(false);
  }
});

$("send").addEventListener("click", async () => {
  const cfg = form();
  const problem = H.validate(cfg);
  if (problem) return show(problem, "error");
  const asked = ask(cfg, true);
  busy(true);
  try {
    // the note lets the background finish the send if this popup is closed by the question
    const saved = await save({ pending_send: Date.now() });
    $("domains").value = saved.domains;
    if (!(await asked)) {
      await chrome.storage.local.remove("pending_send");
      return show("the browser did not allow reading those sites' cookies", "error");
    }
    show("sending…");
    const r = await chrome.runtime.sendMessage({ type: "send" });
    if (!r?.ok) return show(r?.error ?? "failed", "error");
    const none = r.empty?.length ? ` No cookies for ${r.empty.join(", ")}: log in there and send again.` : "";
    show(`sent ${r.sent} cookies; Hyrust now holds ${r.stored} for those sites.${none}`, r.empty?.length ? "warn" : "ok");
  } finally {
    busy(false);
  }
});

// The page in front, to Nexus (the game library).
$("game").addEventListener("click", async () => {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab?.url || !/^https?:/.test(tab.url)) return show("open a game's page first", "error");
  busy(true);
  try {
    show("adding…");
    const r = await chrome.runtime.sendMessage({ type: "game", url: tab.url });
    show(r?.ok ? r.text : (r?.error ?? "failed"), r?.ok ? "ok" : "error");
  } finally {
    busy(false);
  }
});

void load();
