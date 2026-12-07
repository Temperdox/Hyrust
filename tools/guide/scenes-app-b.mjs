// The app, second part: subscriptions, downloader, duplicates, low quality, statistics.
export default (h) => {
  const say = async (label, q, max) => console.log("  [" + label + "]", await h.flat(q, max || 500));
  return {
    async "subs"() {
      await h.go(h.APP + "/", 3500);
      await h.rail("subscriptions"); await h.sleep(2500);
      await h.shot("subs-overview", [{ q: { card: "needs attention" }, n: 1, pad: 3 }, { q: { card: "recent checks" }, n: 2, pad: 3 }, { q: { text: "import" }, n: 3 }, { q: { text: "+ new collection" }, n: 4, where: "tr" }, { q: { nth: [".sub-panel", 0] }, n: 5, pad: 3 }, { q: { nth: [".sub-panel", 1] }, n: 6, pad: 3 }]);
      await h.click({ nth: [".sub-hero", 0] }); await h.sleep(1200);
      await h.shot("subs-open", [{ q: { nth: [".sub-panel .facts", 0] }, n: 1 }, { q: { nth: [".sub-panel .heat", 0] }, n: 2 }, { q: { nth: [".sub-panel .actions", 0] }, n: 3, where: "tr" }, { q: { nth: [".sub-panel .follow", 0] }, n: 4 }, { q: { nth: [".q-row", 1] }, n: 5 }, { q: { nth: [".q-row .q-actions", 0] }, n: 6, where: "tr" }, { q: { nth: [".sub-runs", 0] }, n: 7 }]);
    },
    async "subs-settings"() {
      const b = await h.ev(`(()=>{const p=G.nth('.sub-panel',0);const b=[...p.querySelectorAll('button')].find(x=>x.innerText.trim()==='settings');b.click();return 1})()`); await h.sleep(1200);
      await h.shot("subs-settings", [{ q: { nth: [".sub-panel input", 0] }, n: 1 }, { q: { nth: [".sub-panel .select", 0] }, n: 2 }, { q: { nth: [".sub-panel .select", 1] }, n: 3, where: "tr" }, { q: [{ nth: [".sub-panel .select", 2] }, { nth: [".sub-panel input", 2] }], n: 4 }, { q: { nth: [".sub-panel input", 3] }, n: 5 }, { q: { text: "save" }, n: 6 }]);
      await h.click({ text: "cancel" }); await h.sleep(500);
    },
    async "subs-new"() {
      await h.click({ text: "+ new collection" }); await h.sleep(1200);
      await h.shot("subs-new", [{ q: { text: "+ new collection" }, n: 1, where: "tr" }, { q: { nth: [".card input", 0] }, n: 2 }, { q: { nth: [".card .select", 0] }, n: 3 }, { q: { nth: [".card input", 1] }, n: 4 }, { q: { text: "create" }, n: 5 }], { clip: [290, 40, 1150, 600] });
      await h.click({ text: "cancel" }); await h.sleep(500);
    },
    async "subs-import"() {
      await h.ev(`(()=>{const json=JSON.stringify({hyrust:"collection",version:1,name:"goodies",site:"e926.net tag search",queries:[{text:"feral solo wolf detailed_background -text order:score",name:"wolves",tags:[]},{text:"zero_pictured scenery waterfall -text",name:"waterfalls",tags:[]},{text:"zero_pictured scenery sunset -text -animated order:score",name:"sunsets",tags:[]}],check_period_secs:86400,initial_file_limit:20,periodic_file_limit:20,tags:["from:a friend"]});
        const f=new File([json],"goodies.hyrust-collection.json",{type:"application/json"});const dt=new DataTransfer();dt.items.add(f);const i=G.slot().querySelector('.subs-bar input[type=file]');i.files=dt.files;i.dispatchEvent(new Event("change",{bubbles:true}));return 1})()`); await h.sleep(1500);
      await h.shot("subs-import", [{ q: ".dialog .share-site", n: 1 }, { q: ".dialog .share-pick", n: 2 }, { q: ".dialog .share-choice:not(.on)", n: 3 }, { q: ".dialog .primary", n: 4, where: "tr" }]);
      await h.click(".dialog .share-choice:not(.on) input"); await h.sleep(700);
      await h.shot("subs-import-new", [{ q: ".dialog .share-choice.on", n: 1 }, { q: ".dialog .primary", n: 2, where: "tr" }], { clip: ".dialog", margin: 40 });
      await h.esc();
    },
    async "downloader"() {
      await h.rail("downloader"); await h.sleep(2500);
      await h.shot("dl-overview", [{ q: { card: "new import" }, n: 1, pad: 3 }, { q: { card: "jobs" }, n: 2, pad: 3 }, { q: ".page-slot:not([hidden]) .job-detail", n: 3, pad: 3, where: "tr" }, { q: ".downloads", n: 4, where: "tr" }]);
      for (const tab of ["gallery", "watcher", "local files", "server paths"]) { await h.ev(`(()=>{const c=G.card('new import');const b=[...c.querySelectorAll('button')].find(x=>x.innerText.trim()===${JSON.stringify(tab)});b.click();return 1})()`); await h.sleep(700); await h.shot("dl-" + tab.replace(" ", "-"), [], { clip: { card: "new import" }, margin: 20 }); }
    },
    async "dupes"() {
      await h.rail("duplicates"); await h.sleep(3000);
      await h.shot("dupes-overview", [{ q: { card: "duplicates" }, n: 1, pad: 3 }, { q: { card: "find more pairs" }, n: 2, pad: 3 }, { q: { card: "settle in bulk" }, n: 3, pad: 3 }, { q: { card: "keys" }, n: 4, pad: 3 }]);
      await h.ev(`window.dispatchEvent(new KeyboardEvent('keydown',{key:'d',bubbles:true}))`); await h.sleep(2500);
      await h.shot("dupes-diff", [{ q: { nth: [".dupes-side ~ * img, .page-slot:not([hidden]) img", 0] }, n: 1, pad: 0 }, { q: { nth: [".dupes-side ~ * img, .page-slot:not([hidden]) img", 1] }, n: 2, pad: 0, where: "tr" }, { q: { text: "◀ left is better" }, n: 3 }, { q: [{ text: "same, keep both" }, { text: "skip" }], n: 4 }, { q: { text: "right is better" }, n: 5, where: "tr" }]);
    },
    async "quality"() {
      await h.rail("low quality"); await h.sleep(3000);
      await h.shot("quality", [{ q: { slot: ".quality-bar" }, n: 1, pad: 3 }, { q: { slot: ".search-panel .predicates" }, n: 2 }, { q: { slot: ".content" }, n: 3, pad: 3, where: "tr" }]);
    },
    async "stats"() {
      await h.rail("statistics"); await h.sleep(3500);
      await h.shot("stats", [{ q: ".page-slot:not([hidden]) .stats-side", n: 1, pad: 3 }, { q: [{ nth: [".big-number", 0] }, { nth: [".big-number", 5] }], n: 2 }, { q: { card: "activity" }, n: 3, pad: 3 }, { q: { card: "imports" }, n: 4, pad: 3, where: "tr" }]);
      await h.scrollTo({ card: "library growth" }); await h.shot("stats-more");
    },
  };
};
