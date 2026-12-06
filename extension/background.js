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
  { id: "hyrust-image", title: "Send image to Hyrust", contexts: ["image"] },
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
// popup shows.
async function tell(ok, text) {
  await chrome.storage.local.set({ last_web: { ok, text, at: Date.now() } });
  try {
    chrome.action.setBadgeBackgroundColor({ color: ok ? "#2f9e62" : "#d6336c" });
    chrome.action.setBadgeText({ text: ok ? "✓" : "!" });
    setTimeout(() => chrome.action.setBadgeText({ text: "" }), 6000);
    chrome.notifications.create("hyrust-" + Date.now(), { type: "basic", iconUrl: "icon.png", title: ok ? "Hyrust" : "Hyrust: not sent", message: text });
  } catch {
    // the line in the popup is still there
  }
}

async function clicked(info, tab) {
  try {
    const cfg = await H.settings();
    let body;
    if (info.menuItemId === "hyrust-image" || info.menuItemId === "hyrust-video") {
      if (!H.bestImage(info.srcUrl || "")) throw new Error("this one has no web address to download from (the page draws it itself)");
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
    await tell(true, await H.sendWeb(cfg, body));
  } catch (e) {
    await tell(false, message(e));
  }
}
chrome.contextMenus.onClicked.addListener(clicked);
globalThis.HyrustMenu = { clicked };

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "hyrust-send") void sendNow();
});
