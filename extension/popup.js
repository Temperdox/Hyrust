import { settings } from "./background.js";

const $ = (id) => document.getElementById(id);

function show(text, isError = false) {
  const el = $("status");
  el.textContent = text;
  el.className = isError ? "error" : "muted";
}

async function load() {
  const cfg = await settings();
  $("server").value = cfg.server;
  $("key").value = cfg.key;
  $("domains").value = cfg.domains;
  $("every").value = String(cfg.every_hours);
  const extra = await chrome.storage.local.get(["last_sent_ms", "last_count", "last_error"]);
  if (extra.last_error) show(`last attempt failed: ${extra.last_error}`, true);
  else if (extra.last_sent_ms) show(`last sent ${new Date(extra.last_sent_ms).toLocaleString()} · ${extra.last_count} cookies`);
}

async function save() {
  await chrome.storage.local.set({
    server: $("server").value.trim(),
    key: $("key").value.trim(),
    domains: $("domains").value,
    every_hours: Number($("every").value),
  });
  await chrome.runtime.sendMessage({ type: "schedule" });
  show("saved");
}

$("save").addEventListener("click", () => void save());
$("send").addEventListener("click", async () => {
  await save();
  show("sending…");
  const r = await chrome.runtime.sendMessage({ type: "send" });
  if (r?.ok) show(`sent ${r.sent} cookies; Hyrust now holds ${r.stored} for those sites`);
  else show(r?.error ?? "failed", true);
});

void load();
