// The app, third part: keys, accounts, audit log, settings, stream mode, themes, notices, pages.
export default (h) => {
  const say = async (label, q, max) => console.log("  [" + label + "]", await h.flat(q, max || 500));
  const card = async (name, title, marks = [], opts = {}) => { await h.scrollTo({ card: title }, opts.block || "start"); await h.shot(name, marks, { clip: { card: title }, margin: 22, ...opts }); };
  // The daemon card shows the downloader's user agent; it stays out of every picture.
  const hideDaemon = () => h.ev(`(()=>{const c=G.card('daemon');if(c)c.style.display='none';return !!c})()`);
  const STREAM = "hyrust.stream-mode";
  const stream = async (on, hide) => { await h.ev(`localStorage.setItem(${JSON.stringify(STREAM)}, JSON.stringify({enabled:${on},profiles:[{id:"default",name:"everything",blur:["*"],hide:[]},{id:"p2",name:"on stream",blur:["species:dragon","species:bird"],hide:["species:fox","species:deer"]}],active:["p2"],strength:28,hideEnabled:${hide},resume:{enabled:true,hideEnabled:true}}))`); };
  return {
    async "keys"() {
      await h.go(h.APP + "/", 3500);
      await h.rail("agents"); await h.sleep(2500);
      await h.type({ slot: ".keys-form input" }, "tagging agent"); await h.sleep(300);
      await h.ev(`(()=>{const c=G.card('new agent key');const b=[...c.querySelectorAll('button')].find(x=>x.innerText.trim()==='tagger');if(b)b.click();return 1})()`); await h.sleep(600);
      await h.shot("keys-overview", [{ q: { card: "new agent key" }, n: 1, pad: 3 }, { q: { card: "access keys" }, n: 2, pad: 3 }, { q: { card: "content rules" }, n: 3, pad: 3, where: "tr" }]);
      await h.outline(".page-slot:not([hidden]) .keys-form", 3);
      await h.shot("keys-new", [{ q: { slot: ".keys-form input" }, n: 1 }, { q: { slot: ".keys-form .select" }, n: 2 }, { q: { slot: ".keys-form .seg" }, n: 3 }, { q: { nth: [".keys-form label.inline, .keys-form .perm", 1] }, n: 4 }], { clip: { card: "new agent key" }, margin: 22 });
      await say("keys list", { card: "access keys" }, 900); await h.outline(".page-slot:not([hidden]) .keys-list", 4);
      await card("keys-list", "access keys");
      await say("content rules", { card: "content rules" }, 900);
      await card("keys-content-rules", "content rules");
      await say("tagging rules", { card: "tagging rules" }, 900);
      await card("keys-tagging-rules", "tagging rules");
    },
    async "accounts"() {
      await h.rail("accounts"); await h.sleep(2500);
      await h.shot("accounts-overview", [{ q: { card: "sign-up and guests" }, n: 1, pad: 3 }, { q: { card: "waiting for approval" }, n: 2, pad: 3 }, { q: ".page-slot:not([hidden]) .reports-card", n: 3, pad: 3 }, { q: ".page-slot:not([hidden]) .requests-card", n: 4, pad: 3 }]);
      await h.outline(".page-slot:not([hidden]) .account-settings", 3);
      await h.shot("accounts-settings", [], { clip: { card: "sign-up and guests" }, margin: 22 });
      await card("accounts-add", "add an account");
      await card("accounts-approval", "waiting for approval", [{ q: { text: "approve" }, n: 1 }, { q: { text: "turn down" }, n: 2, where: "tr" }]);
      await h.scrollTo(".page-slot:not([hidden]) .requests-card");
      await h.shot("accounts-requests", [{ q: { text: "accept without adding it" }, n: 1 }, { q: { text: "accept" }, n: 2 }, { q: { text: "deny" }, n: 3, where: "tr" }], { clip: ".page-slot:not([hidden]) .requests-card", margin: 22 });
      await h.scrollTo({ card: "accounts" }); await say("accounts list", { card: "accounts" }, 900); await h.outline(".page-slot:not([hidden]) .keys-list:not(.attention)", 4);
      await h.shot("accounts-list", [], { clip: { card: "accounts" }, margin: 22 });
      await card("accounts-invites", "invite codes");
      await h.scrollTo(".page-slot:not([hidden]) .reports-card");
      await h.ev(`(()=>{const c=G.slot().querySelector('.reports-card');const b=[...c.querySelectorAll('span')].filter(x=>x.innerText.trim()==='review');b[b.length-1].closest('button,li,div').click();return 1})()`); await h.sleep(2500);
      await h.scrollTo(".page-slot:not([hidden]) .reports-card");
      await say("review", ".page-slot:not([hidden]) .reports-card", 1200); await h.outline(".page-slot:not([hidden]) .reports-card", 5);
      await h.shot("accounts-review");
    },
    async "blocks"() {
      await h.go(h.APP + "/", 3500);
      // start clean: lift what earlier runs left, then ban one account for good
      const api = (method, path, body) => h.ev(`(async()=>{const k=JSON.parse(localStorage.getItem("hyrust.connection")).key;const r=await fetch("/api/v1"+${JSON.stringify(path)},{method:${JSON.stringify(method)},headers:{"Hyrust-Access-Key":k,"content-type":"application/json"},body:${body ? JSON.stringify(JSON.stringify(body)) : "undefined"}});return JSON.stringify(await r.json().catch(()=>null))})()`).then((t) => JSON.parse(t));
      for (const b of await api("GET", "/blocks")) if (b.active) await api("DELETE", "/blocks/" + b.id);
      const users = await api("GET", "/users");
      const id = (n) => users.find((u) => u.name === n).id;
      await api("POST", "/blocks", { kind: "ban", user: id("bramble"), minutes: null, reason: "reposting removed pictures after two warnings" });
      await api("POST", "/blocks", { kind: "ban", addresses: ["203.0.113.0/24"], minutes: 10080, reason: "sign-up spam from this range" });
      await h.rail("accounts"); await h.sleep(2500);
      const row = (name, button) => h.ev(`(()=>{const b=[...G.slot().querySelectorAll('.key-row')].filter(r=>r.querySelector('b')?.innerText.trim()===${JSON.stringify(name)}).flatMap(r=>[...r.querySelectorAll('button')]).find(x=>x.innerText.trim()===${JSON.stringify(button)});if(b){b.scrollIntoView({block:'center'});b.click()}return !!b})()`);
      console.log("  kick button", await row("sorrel", "kick")); await h.sleep(700);
      await h.type(".block-dialog textarea", "arguing in the comments: take an hour off"); await h.sleep(300);
      await h.shot("blocks-dialog", [{ q: ".block-kind", n: 1 }, { q: ".block-durations", n: 2, where: "tr" }, { q: ".block-dialog textarea", n: 3, where: "tr" }, { q: ".block-dialog label.inline", n: 4, where: "tr" }, { q: ".block-dialog .dialog-actions .danger", n: 5, where: "tr" }], { clip: ".block-dialog", margin: 26 });
      await h.click(".block-dialog .dialog-actions .danger"); await h.sleep(1500);
      await h.scrollTo({ card: "accounts" });
      await h.shot("blocks-accounts", [{ q: { nth: [".account-actions", 0] }, n: 1 }, { q: { nth: [".key-head .chip.warn", 1] }, n: 2 }], { clip: { card: "accounts" }, margin: 22 });
      await card("blocks-list", "kicked and banned", [{ q: { nth: [".block-left", 0] }, n: 1 }, { q: { nth: [".block-row button", 0] }, n: 2, where: "tr" }, { q: { text: "block an address" }, n: 3 }]);
      await card("accounts-invites", "invite codes");
      // what the kicked person sees: sign out of the app, then sign in as them
      await h.click({ tip: "disconnect" }); await h.sleep(1500);
      await h.ev(`(()=>{const b=[...document.querySelectorAll('.connect-modes button')].find(x=>x.innerText.trim()==='account');b&&b.click();return !!b})()`); await h.sleep(400);
      await h.type(".connect input[autocomplete=username]", "sorrel"); await h.type(".connect input[type=password]", "demo-password-1"); await h.sleep(300);
      await h.click(".connect button[type=submit]"); await h.sleep(2000);
      await h.shot("blocked-app", [], { clip: ".blocked-card", margin: 40 });
      await h.go(h.APP + "/", 3000);
    },
    async "audit"() {
      await h.rail("audit"); await h.sleep(2500);
      await say("audit", { card: "audit log" }, 900); await h.outline(".page-slot:not([hidden]) .audit-card", 4);
      await h.shot("audit");
    },
    async "settings"() {
      await h.rail("settings"); await h.sleep(3000); await hideDaemon();
      await h.shot("settings-overview");
      for (const [n, t] of [["library", "library"], ["stream", "stream mode"], ["backdrop", "background pictures"], ["routes", "network routes"], ["solver", "FlareSolverr"], ["limits", "rate limits"], ["params", "query parameters"], ["siblings", "tag siblings and parents"], ["headers", "headers"], ["cookies", "site cookies"], ["source-tags", "source tags"], ["extension", "companion extension"]]) { await hideDaemon(); await card("settings-" + n, t); }
      console.log("  ua on page:", await h.ev(`document.body.innerText.includes('temperdox')`));
    },
    async "stream"() {
      await stream(true, false); await h.go(h.APP + "/", 3500); await h.rail("archive"); await h.sleep(2500);
      await h.shot("stream-blur", [{ q: { text: "stream mode" }, n: 1, where: "tr" }, { q: { nth: [".cell", 4] }, n: 2 }]);
      await stream(true, true); await h.go(h.APP + "/", 3500); await h.rail("archive"); await h.sleep(2500);
      await h.shot("stream-hide", [{ q: ".statusbar-end", n: 1, where: "tr" }, { q: ".statusbar-text", n: 2, where: "tr" }]);
      await h.rail("settings"); await h.sleep(2500); await hideDaemon();
      await say("stream card", { card: "stream mode" }, 1500);
      await card("stream-settings", "stream mode", [{ q: { slot: ".stream-switches" }, n: 1 }, { q: { slot: ".stream-profiles" }, n: 2 }, { q: { slot: ".stream-lists" }, n: 3 }]);
      await stream(false, false); await h.go(h.APP + "/", 3500); await h.rail("archive"); await h.sleep(2000);
      await h.shot("stream-off", [{ q: { text: "stream mode" }, n: 1, where: "tr" }]);
    },
    async "chrome"() {
      await h.rail("archive"); await h.sleep(2000);
      await h.mouse(760, 500, "move"); await h.sleep(500); await h.shot("plain-archive");
      await h.click(".bell button"); await h.sleep(900);
      await h.shot("notices", [{ q: ".bell button", n: 1 }, { q: ".notice-panel", n: 2, pad: 3 }], { clip: ".notice-panel", margin: 70 });
      await h.esc(); await h.mouse(600, 940); await h.sleep(300);
      const tp = await h.at(".theme-controls .theme-pick"); await h.mouse(tp.x, tp.y); await h.sleep(900);
      await h.shot("themes", [{ q: ".theme-menu", n: 1 }, { q: ".theme-controls .mode-toggle", n: 2, where: "tr" }, { q: { text: "stream mode" }, n: 3 }], { clip: [840, 440, 600, 520] });
      await h.esc(); await h.mouse(600, 940); await h.sleep(300);
      await h.click(".theme-controls .mode-toggle"); await h.sleep(900);
      await h.shot("theme-light");
      await h.click(".theme-controls .mode-toggle"); await h.sleep(500);
      await h.mouse(760, 500, "move"); await h.sleep(600);
      await h.shot("pages", [{ q: ".topbar .tabs", n: 1 }, { q: ".topbar .primary", n: 2, where: "tr" }, { q: ".topbar .stat-pills", n: 3 }, { q: ".sync", n: 4, where: "tr" }]);
    },
  };
};
