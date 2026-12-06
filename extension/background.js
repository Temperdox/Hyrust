// Hyrust companion, background: sends when the popup asks, when the
// schedule comes round, and when the browser has just granted the
// permission a send was waiting for. Nothing is sent anywhere but the
// Hyrust address in the settings.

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

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "hyrust-send") void sendNow();
});
