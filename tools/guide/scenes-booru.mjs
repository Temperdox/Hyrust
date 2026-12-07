// The booru: what a guest sees, then a signed-in user.
export default (h) => {
  const say = async (label, q, max) => console.log("  [" + label + "]", await h.flat(q, max || 700));
  return {
    async "booru-guest"() {
      await h.booruAs(null);
      await say("who", "#who"); await say("viewhead", "#viewhead");
      await h.shot("booru-guest", [{ q: "#who", n: 1, where: "tr" }, { q: "#grid", n: 2, pad: 2 }]);
      await h.ev(`(document.querySelector('#who button, #who a')||{click(){}}).click()`); await h.sleep(900);
      await say("sign in", "#dlg, #ac, .dlg"); await h.shot("booru-signin");
    },
    async "booru-home"() {
      await h.booruAs("sorrel");
      await say("home", "main", 900);
      await h.shot("booru-home", [{ q: "#nav", n: 1 }, { q: "#side .sform", n: 2 }, { q: "#side .side-tools", n: 3 }, { q: "#stags", n: 4, pad: 3 }, { q: "#grid", n: 5, pad: 2, where: "tr" }, { q: "#acct-btn", n: 6, where: "tr" }, { q: ".status", n: 7, pad: 2, where: "tr" }]);
    },
    async "booru-search"() {
      await h.ev(`[...document.querySelectorAll("#nav a")][1].click()`); await h.sleep(1500);
      await h.ev(`document.querySelector('#search').focus()`); await h.typeKeys("dragon -fo"); await h.sleep(900);
      await say("ac", "#ac");
      await h.shot("booru-search", [{ q: "#search", n: 1 }, { q: "#ac", n: 2 }], { clip: [0, 40, 760, 480] });
      await h.ev(`(()=>{const s=document.querySelector('#search');s.value='forest -species:fox';doSearch();return 1})()`); await h.sleep(1800);
      await h.shot("booru-results", [{ q: "#search", n: 1 }, { q: "#viewhead", n: 2 }, { q: "#stags", n: 3, pad: 3 }, { q: "#layout-btn", n: 4, where: "tr" }]);
      await h.click("#layout-btn"); await h.sleep(600); await say("layout", "#layout-pop");
      await h.shot("booru-layout", [{ q: "#layout-pop", n: 1 }], { clip: [0, 40, 760, 520] });
      await h.ev(`document.body.click()`);
      await h.ev(`(()=>{const s=document.querySelector('#search');s.value='';doSearch();return 1})()`); await h.sleep(1800);
    },
    async "booru-viewer"() {
      await h.ev(`openViewer(Math.max(0, state.posts.findIndex((p, i) => i > 8 && !JSON.stringify(p).includes("enlarged") && !JSON.stringify(p).includes("webm")))).then(()=>1)`); await h.sleep(2500);
      await h.mouse(700, 500, "move"); await h.sleep(500);
      await h.shot("booru-viewer", [{ q: ".vtop button:last-child", n: 1, where: "tr" }, { q: "#strip .sthumb.cur", n: 2, pad: 2 }]);
      await h.ev(`openPost().then(()=>1)`); await h.sleep(2500);
      await h.shot("booru-post", [{ q: "#psearch", n: 1, pad: 1 }, { q: "#pacts", n: 2, pad: 1, where: "rm" }, { q: "#ptags", n: 3, pad: 1, where: "rm" }]);
      await h.ev(`(()=>{const b=[...document.querySelectorAll('#pacts button')].find(x=>x.innerText.trim()==='report');b.click();return 1})()`); await h.sleep(900);
      await h.ev(`(()=>{const c=[...document.querySelectorAll("#dlg input[type=checkbox]")];if(c[1])c[1].click();return c.length})()`); await h.shot("booru-report", [{ q: "#dlg label", n: 1 }, { q: "#dlg input:not([type=checkbox]), #dlg textarea", n: 2 }, { q: "#dlg button:last-child", n: 3, where: "tr" }], { clip: "#dlg > *", margin: 60 });
      await h.esc(); await h.ev(`(document.querySelector('#dlg .x, #dlg button')||{click(){}}).click()`); await h.sleep(300);
      await h.ev(`(()=>{const b=[...document.querySelectorAll('#pacts button')].find(x=>x.innerText.includes('collection'));b.click();return 1})()`); await h.sleep(900);
      await h.shot("booru-collect", [{ q: "#ctx", n: 1 }], { clip: [0, 40, 700, 520] });
      await h.esc(); await h.ev(`document.body.click()`); await h.ev(`closePost()`); await h.ev(`closeViewer()`); await h.sleep(500);
    },
    async "booru-places"() {
      await h.ev(`[...document.querySelectorAll('#nav a')][2].click()`); await h.sleep(1800);
      await h.shot("booru-favourites", [{ q: { nth: ["#nav a", 2] }, n: 1 }, { q: "#viewhead", n: 2 }]);
      await h.ev(`openCollections()`); await h.sleep(1800); await say("collections", "#page, main", 900);
      await h.shot("booru-collections", [{ q: { text: "+ new collection" }, n: 1 }, { q: "#page .card, #page section", n: 2, pad: 3 }]);
      await h.ev(`openSettings()`); await h.sleep(1500);
      await h.shot("booru-settings", [{ q: ".acct-top", n: 1 }, { q: "#ac-bio", n: 2 }, { q: "#ac-black", n: 3 }, { q: "#ac-follow", n: 4, where: "tr" }, { q: "#ac-secrets", n: 5, pad: 3 }]);
      const sec = async (name, i, marks = []) => { await h.ev(`document.querySelectorAll('#settings section.card')[${i}].scrollIntoView({block:'start'})`); await h.sleep(900); await h.shot(name, marks, { clip: "#settings section.card:nth-of-type(" + (i + 1) + ")", margin: 18 }); };
      await h.ev(`(()=>{const a=document.querySelector('#st-blur');if(a){a.value=['species:dragon','species:bird'].join(String.fromCharCode(10));a.dispatchEvent(new Event('input',{bubbles:true}))}const b=document.querySelector('#st-hide');if(b){b.value='species:fox';b.dispatchEvent(new Event('input',{bubbles:true}))}const s=document.querySelector('#st-save');if(s)s.click();return 1})()`); await h.sleep(600);
      await h.ev(`setStream({enabled:true,hideEnabled:true}).then(()=>1)`); await h.sleep(900);
      await sec("booru-stream-settings", 1, [{ q: "#settings .st-switches", n: 1 }, { q: "#st-profiles", n: 2 }, { q: "#settings .stream-cols", n: 3 }, { q: "#st-save", n: 4 }]);
      await h.ev(`(()=>{const l=document.querySelector('#pz-line');l.value='( species:dragon ~night ~forest ) -species:bird';l.dispatchEvent(new Event('input',{bubbles:true}));l.dispatchEvent(new Event('change',{bubbles:true}));return 1})()`); await h.sleep(900);
      await sec("booru-builder", 2, [{ q: "#bk", n: 1, pad: 0 }, { q: "#pz-line", n: 2 }, { q: ["#pz-blur", "#pz-hide"], n: 3 }]);
      await sec("booru-cheatsheet", 3);
      await sec("booru-ambient", 4);
      await sec("booru-theme", 5);
      await h.ev(`closeSettings()`); await h.ev(`[...document.querySelectorAll("#nav a")][1].click()`); await h.sleep(2500);
      await h.ev(`(()=>{const p=document.querySelector("#layout-pop");if(p&&p.getBoundingClientRect().width)toggleLayoutPop();return 1})()`); await h.mouse(700, 8, "move"); await h.sleep(500);
      await h.shot("booru-stream-on", [{ q: "#spill", n: 1, where: "tr" }, { q: "#s-total", n: 2, where: "tr" }]);
      await h.ev(`toggleStream()`); await h.sleep(1200);
      await h.shot("booru-stream-off", [{ q: "#spill", n: 1, where: "tr" }, { q: "#themes", n: 2, where: "tr" }]);
      await h.ev(`document.querySelectorAll('#themes .theme-dot')[2].click()`); await h.sleep(900); await h.shot("booru-theme-mocha");
      await h.ev(`document.querySelectorAll('#themes .theme-dot')[0].click()`); await h.sleep(500);
      await h.click("#acct-btn"); await h.sleep(700); await say("acct menu", "#acctm"); await h.shot("booru-acct-menu", [{ q: "#acctm", n: 1 }], { clip: [840, 0, 600, 520] });
      await h.ev(`document.body.click()`);
      await h.ev(`(()=>{const m=document.querySelector('#acctm');if(m&&m.getBoundingClientRect().width)document.querySelector('#acct-btn').click();return 1})()`); await h.sleep(400);
      await h.ev(`openSlideshow()`); await h.sleep(3000); await h.shot("booru-slideshow", [{ q: "#page .card, #page section", n: 1, pad: 3 }, { q: { text: "start slideshow" }, n: 2, where: "tr" }]);
      // for the picture of it running: draw from the hand-picked wallpapers alone
      const tick = (name) => h.ev(`(()=>{const l=[...document.querySelectorAll('#page label')].find(x=>x.innerText.trim().split(String.fromCharCode(10))[0].trim().startsWith(${JSON.stringify(name)}));const c=l&&l.querySelector('input[type=checkbox]');if(c)c.click();return !!c})()`);
      await h.ev(`(()=>{const q=document.querySelector('#ss-q');q.value='';q.dispatchEvent(new Event('input',{bubbles:true}));q.dispatchEvent(new Event('change',{bubbles:true}));return 1})()`);
      console.log('  ticks', await tick('posts'), await tick('wallpapers')); await h.sleep(400);
      await h.ev(`ssToggle()`); await h.sleep(6000); await h.mouse(700, 420, "move"); await h.sleep(700); console.log(await h.ev(`G.outline("#ss-dock",3)+G.outline("#ss-panel",2)`)); await h.shot("booru-slideshow-running", [{ q: "#ssp-head", n: 1, where: "tr" }, { q: "#ss-keys", n: 2 }, { q: "#ss-go", n: 3, where: "tr" }]);
      await h.ev(`ssToggle()`); await h.sleep(800); await tick('wallpapers'); await tick('posts'); await h.sleep(300);
      await h.ev(`document.querySelector('#page .back, #page button').click()`); await h.sleep(500);
      await h.ev(`openUser && [...document.querySelectorAll('#acctm *')].find(x=>x.innerText.trim()==='my page')?.click()`); await h.sleep(2000); await h.shot("booru-profile");
    },
    async "connect"() {
      const url = "file:///" + process.cwd().split("\\").join("/") + "/crates/hyrust-connect/src/shell.html";
      await h.send("Page.addScriptToEvaluateOnNewDocument", { source: "window.ipc = window.ipc || { postMessage() {} };" });
      await h.go(url, 1500);
      const conns = [{ name: "Home", hyrust: "http://192.168.1.20:8787", booru: "http://192.168.1.20:8872" }, { name: "River's library", hyrust: "https://hyrust.example.net", booru: "https://booru.example.net" }];
      await h.ev(`setState(${JSON.stringify({ connections: conns, active: 0, view: "hyrust", managing: true, trouble: "" })})`); await h.sleep(600);
      console.log(await h.ev(`G.outline('body',3)`));
      await h.shot("connect-page", [{ q: "#list", n: 1, pad: 3 }, { q: "form, #form, .form", n: 2, pad: 3 }]);
      await h.ev(`setState(${JSON.stringify({ connections: conns, active: 0, view: "hyrust", managing: false, trouble: "" })})`); await h.sleep(600);
      console.log("bar:", await h.ev(`JSON.stringify((document.querySelector('.bar,#bar,header')||document.body).getBoundingClientRect())`));
      await h.shot("connect-bar");
    },
  };
};
