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
];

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

// Tell what became of a send: at once when Hyrust already knows the
// answer, otherwise when its download is done.
async function report(cfg, r) {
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
    if (j.failed >= 1 || String(j.state).toLowerCase() === "failed") return tell(false, "Hyrust could not download it" + (note && !shown ? `: ${note}` : "."), id);
    if (shown || note.startsWith("already in db")) return tell(true, "Already in Hyrust: skipped.", id);
    return tell(true, "Skipped" + (note ? `: ${note}` : "."), id);
  }
  await tell(true, `Sent ${r.count} files to Hyrust` + (r.known ? ` (${r.known} already there).` : "."), id);
  const j = await finished(cfg, r.job.id, 240).catch(() => null);
  if (!j) return;
  const parts = [plural(j.files, "new file", "new files")];
  if (j.skipped) parts.push(`${j.skipped} already in Hyrust: skipped`);
  if (j.failed) parts.push(`${j.failed} failed`);
  return tell(j.failed === 0, parts.join(", ") + ".", id);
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

async function clicked(info, tab) {
  try {
    const cfg = await H.settings();
    let body;
    const extra = {};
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
      let images = [];
      try {
        const got = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: H.collectImages });
        images = got?.[0]?.result || [];
      } catch {
        // a page the browser keeps extensions out of: Hyrust may still know it
      }
      body = { page: info.pageUrl || tab?.url || null, images, whole_page: true, title: tab?.title || null };
    } else {
      return;
    }
    await report(cfg, await H.sendWeb(cfg, body, extra));
  } catch (e) {
    await tell(false, message(e));
  }
}
chrome.contextMenus.onClicked.addListener(clicked);
globalThis.HyrustMenu = { clicked };

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "hyrust-send") void sendNow();
});
