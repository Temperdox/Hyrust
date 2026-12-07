// Screenshot harness for the guide: drives a headless Chrome over the DevTools
// protocol against a demo Hyrust, draws numbered red boxes on what a step
// points at, and saves the picture.
//
//   node tools/guide/harness.mjs <scenes.mjs> <out-dir> <profile-dir> <key-file> [only-name ...]
//
// The demo daemon is expected on 127.0.0.1:18901 (app) and :18903 (booru).
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [scenesFile, outDir, profile, keyFile, ...only] = process.argv.slice(2);
const APP = "http://127.0.0.1:18901";
const BOORU = "http://127.0.0.1:18903";
const KEY = fs.readFileSync(keyFile, "utf8").trim();
const port = 19500 + Math.floor(Math.random() * 400);
const W = 1440, H = 960;
const chrome = spawn(process.env.CHROME || "C:/Program Files/Google/Chrome/Application/chrome.exe",
  ["--headless=new", `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, `--window-size=${W},${H}`, "--no-first-run", "--hide-scrollbars", "--force-device-scale-factor=1", "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
await sleep(2500);
const tabs = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const ws = new WebSocket(tabs.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let n = 0; const waits = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && waits.has(d.id)) { waits.get(d.id)(d.result ?? d.error); waits.delete(d.id); } };
const send = (method, params = {}) => new Promise((r) => { const id = ++n; waits.set(id, r); ws.send(JSON.stringify({ id, method, params })); });
const ev = async (expr) => {
  const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error((r.exceptionDetails.exception?.description || JSON.stringify(r.exceptionDetails)).slice(0, 400) + "\n  in: " + expr.slice(0, 160));
  return r.result.value;
};
await send("Page.enable"); await send("DOM.enable");
await send("Emulation.setDeviceMetricsOverride", { width: W, height: H, deviceScaleFactor: 1, mobile: false });
// Helpers that live in every page: finding things by what they say, and the marks.
await send("Page.addScriptToEvaluateOnNewDocument", { source: `
  if (location.origin === ${JSON.stringify(APP)}) { try { if (!localStorage.getItem("hyrust.connection")) localStorage.setItem("hyrust.connection", JSON.stringify({ server: "", key: ${JSON.stringify(KEY)} })); } catch (e) {} }
  window.G = {
    slot: () => document.querySelector(".page-slot:not([hidden])") || document,
    // the first visible element of a kind whose own text matches
    byText(text, sel = "button,a,[role=tab],[role=button],label,h1,h2,h3,summary,span,div", root) {
      const want = text.toLowerCase(); let best = null;
      for (const e of (root || document).querySelectorAll(sel)) {
        const r = e.getBoundingClientRect(); if (!r.width || !r.height) continue;
        const t = (e.innerText || e.textContent || "").trim().toLowerCase();
        if (t === want) return e;
        if (!best && t.startsWith(want) && t.length < want.length + 40) best = e;
      }
      return best;
    },
    byTip(text, root) { const want = text.toLowerCase(); return [...(root || document).querySelectorAll("[title],[data-tip],[aria-label]")].find((e) => { const r = e.getBoundingClientRect(); return r.width && ((e.title || e.dataset.tip || e.getAttribute("aria-label") || "").toLowerCase().startsWith(want)); }) || null; },
    // the card (or section) whose heading says this
    card(text) { const want = text.toLowerCase(); const hd = [...G.slot().querySelectorAll("h2,h3,h4")].find((e) => e.getBoundingClientRect().width && e.innerText.trim().toLowerCase().startsWith(want)); return hd ? hd.closest("section,.card") || hd.parentElement : null; },
    nth(sel, i) { return [...G.slot().querySelectorAll(sel)].filter((e) => e.getBoundingClientRect().width)[i] || null; },
    find(q) { if (!q) return null; if (q instanceof Element) return q; if (typeof q === "string") return document.querySelector(q); if (q.card) return G.card(q.card); if (q.nth) return G.nth(q.nth[0], q.nth[1]); if (q.slot) return G.slot().querySelector(q.slot); if (q.tip) return G.byTip(q.tip); if (q.text) return G.byText(q.text, q.in); return null; },
    COLORS: ["#ff3b4e", "#ff9f1a", "#1fbf75", "#2f8cff", "#a55eea", "#f368e0", "#00b8d4", "#b8860b"],
    clear() { document.getElementById("g-marks")?.remove(); },
    // marks: [{ q, n, pad, where }] : a red rounded box round each, with its number
    mark(marks) {
      G.clear(); const layer = document.createElement("div"); layer.id = "g-marks";
      layer.style.cssText = "position:fixed;inset:0;z-index:2147483647;pointer-events:none;font:700 14px/1 'Segoe UI',system-ui,sans-serif";
      const missing = [];
      marks.forEach((m, i) => {
        let r;
        if (m.rect) r = { left: m.rect[0], top: m.rect[1], width: m.rect[2], height: m.rect[3] };
        else { const els = (Array.isArray(m.q) ? m.q : [m.q]).map(G.find).filter(Boolean); if (!els.length) { missing.push(i + 1); return; }
          const rs = els.map((e) => e.getBoundingClientRect()); const l = Math.min(...rs.map((x) => x.left)), t = Math.min(...rs.map((x) => x.top)), rr = Math.max(...rs.map((x) => x.right)), b = Math.max(...rs.map((x) => x.bottom)); r = { left: l, top: t, width: rr - l, height: b - t }; }
        const pad = m.pad ?? 5, n = m.n ?? i + 1, color = G.COLORS[(n - 1) % G.COLORS.length];
        const x = Math.max(2, r.left - pad), y = Math.max(2, r.top - pad), w = Math.min(innerWidth - x - 2, r.width + pad * 2), h = Math.min(innerHeight - y - 2, r.height + pad * 2);
        const box = document.createElement("div");
        box.style.cssText = "position:absolute;left:" + x + "px;top:" + y + "px;width:" + w + "px;height:" + h + "px;border:3px solid #ff2d43;border-radius:12px;box-shadow:0 0 0 2px rgba(255,255,255,.55),0 4px 18px rgba(0,0,0,.45)";
        const badge = document.createElement("div"); badge.textContent = n;
        const where = m.where || "tl"; const bx = where.includes("r") ? x + w - 13 : x - 13, by = where.includes("b") ? y + h - 13 : where.includes("m") ? y + h / 2 - 13 : y - 13;
        badge.style.cssText = "position:absolute;left:" + Math.max(2, Math.min(innerWidth - 28, bx)) + "px;top:" + Math.max(2, Math.min(innerHeight - 28, by)) + "px;width:26px;height:26px;border-radius:50%;display:grid;place-items:center;color:#fff;background:" + color + ";border:2px solid #fff;box-shadow:0 2px 8px rgba(0,0,0,.5)";
        layer.append(box, badge);
      });
      document.body.append(layer); return missing;
    },
    flat(q, max = 600) { const e = G.find(q); return e ? (e.innerText || "").split(String.fromCharCode(10)).map((x) => x.trim()).filter(Boolean).join(" | ").slice(0, max) : null; },
    click(q) { const e = G.find(q); if (!e) throw new Error("nothing to click: " + JSON.stringify(q)); e.click(); return true; },
    dbl(q) { const e = G.find(q); if (!e) throw new Error("nothing to double-click: " + JSON.stringify(q)); e.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); return true; },
    type(q, text) { const e = G.find(q); if (!e) throw new Error("nothing to type in: " + JSON.stringify(q)); e.focus(); const set = Object.getOwnPropertyDescriptor(e.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, "value").set; set.call(e, text); e.dispatchEvent(new Event("input", { bubbles: true })); return true; },
    key(k, opts = {}) { (document.activeElement && document.activeElement !== document.body ? document.activeElement : window).dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, ...opts })); return true; },
    outline(root, depth = 4) { const out = []; const walk = (e, d) => { if (d > depth) return; for (const c of e.children) { const r = c.getBoundingClientRect(); if (!r.width || !r.height) continue; const t = (c.childElementCount ? "" : (c.innerText || "").trim().slice(0, 30)); out.push("  ".repeat(d) + c.tagName.toLowerCase() + (c.id ? "#" + c.id : "") + (c.className && typeof c.className === "string" ? "." + c.className.trim().split(/\\s+/).join(".") : "") + (c.title ? " [" + c.title.slice(0, 30) + "]" : "") + (t ? ' "' + t + '"' : "")); walk(c, d + 1); } }; walk(G.find(root) || document.body, 0); return out.join("\\n"); },
  };` });

const go = async (url, wait = 2500) => { await send("Page.navigate", { url }); await sleep(wait); };
const js = (fn, ...args) => ev(`(${fn})(${args.map((a) => JSON.stringify(a)).join(",")})`);
const click = (q) => ev(`G.click(${JSON.stringify(q)})`);
const dbl = (q) => ev(`G.dbl(${JSON.stringify(q)})`);
const type = (q, text) => ev(`G.type(${JSON.stringify(q)}, ${JSON.stringify(text)})`);
const key = (k, opts) => ev(`G.key(${JSON.stringify(k)}, ${JSON.stringify(opts || {})})`);
const outline = async (root, depth) => console.log(await ev(`G.outline(${JSON.stringify(root || "body")}, ${depth || 4})`));
const rail = (tip) => click({ tip });
const flat = (q, max) => ev(`G.flat(${JSON.stringify(q)}, ${max || 600})`);
const scrollTo = async (q, block = "start") => { await ev(`(()=>{const e=G.find(${JSON.stringify(q)});if(e)e.scrollIntoView({block:${JSON.stringify(block)}});return !!e})()`); await sleep(500); };
const at = (q) => ev(`(()=>{const e=G.find(${JSON.stringify(q)});if(!e)return null;const r=e.getBoundingClientRect();return{x:Math.round(r.left+r.width/2),y:Math.round(r.top+r.height/2),l:r.left,t:r.top,w:r.width,h:r.height}})()`);
const esc = async () => { await ev(`window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))`); await sleep(350); };
const files = async (paths, selector) => { const doc = await send("DOM.getDocument", { depth: 0 }); const node = await send("DOM.querySelector", { nodeId: doc.root.nodeId, selector }); await send("DOM.setFileInputFiles", { nodeId: node.nodeId, files: paths }); await sleep(900); };
// real mouse and keyboard, for what only reacts to them
const mouse = async (x, y, kind = "click", button = "left") => {
  if (kind === "move") return send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button, clickCount: kind === "double" ? 2 : 1 });
  await send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button, clickCount: kind === "double" ? 2 : 1 });
};
const center = (q) => ev(`(()=>{const e=G.find(${JSON.stringify(q)});if(!e)return null;const r=e.getBoundingClientRect();return{x:Math.round(r.left+r.width/2),y:Math.round(r.top+r.height/2)}})()`);
const press = async (k, code, vk, modifiers = 0) => { await send("Input.dispatchKeyEvent", { type: "keyDown", key: k, code: code || k, windowsVirtualKeyCode: vk || 0, modifiers }); await send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: code || k, windowsVirtualKeyCode: vk || 0, modifiers }); };
const typeKeys = async (text, gap = 40) => { for (const ch of text) { await send("Input.insertText", { text: ch }); await sleep(gap); } };

// Save what is on screen, with marks drawn first. `clip`: [x, y, w, h], or a query to crop to (with `margin`).
async function shot(name, marks = [], opts = {}) {
  if (marks.length) { const missing = await ev(`G.mark(${JSON.stringify(marks)})`); if (missing.length) console.log(`  ! ${name}: nothing found for mark ${missing.join(", ")}`); }
  let clip;
  if (Array.isArray(opts.clip)) clip = { x: opts.clip[0], y: opts.clip[1], width: opts.clip[2], height: opts.clip[3], scale: 1 };
  else if (opts.clip) { const m = opts.margin ?? 24; const r = await ev(`(()=>{const e=G.find(${JSON.stringify(opts.clip)});if(!e)return null;const r=e.getBoundingClientRect();return[r.left,r.top,r.width,r.height]})()`);
    if (r) { const x = Math.max(0, r[0] - m), y = Math.max(0, r[1] - m); clip = { x, y, width: Math.min(W - x, r[2] + m * 2), height: Math.min(H - y, r[3] + m * 2), scale: 1 }; } else console.log(`  ! ${name}: nothing to crop to`); }
  await sleep(opts.settle ?? 250);
  const s = await send("Page.captureScreenshot", { format: "webp", quality: 90, ...(clip ? { clip } : {}) });
  fs.writeFileSync(path.join(outDir, name + ".webp"), Buffer.from(s.data, "base64"));
  await ev("G.clear()");
  console.log("shot", name);
}
// Sign in to the booru as one of the demo accounts (or out, with no name).
async function booruAs(name) {
  await go(BOORU + "/", 1500);
  await ev(`fetch("/auth/logout",{method:"POST"}).catch(()=>{})`);
  if (name) await ev(`fetch("/auth/login",{method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify({name:${JSON.stringify(name)},password:"demo-password-1"})}).then(r=>r.status)`);
  await go(BOORU + "/", 3000);
}

// A scene file's default export is a function that takes these helpers and
// gives back { name: async () => { ... } }.
const helpers = { APP, BOORU, W, H, sleep, send, ev, go, js, click, dbl, type, key, outline, rail, mouse, center, press, typeKeys, shot, booruAs, flat, scrollTo, at, esc, files };
const scenes = (await import(pathToFileURL(path.resolve(scenesFile)).href)).default(helpers);
await go(APP + "/", 3500);
let failed = 0;
for (const [name, run] of Object.entries(scenes)) {
  if (only.length && !only.some((o) => name.startsWith(o))) continue;
  try { await run(); } catch (e) { failed++; console.log(`FAILED ${name}: ${e.message}`); }
}
ws.close(); chrome.kill();
process.exit(failed ? 1 : 0);
