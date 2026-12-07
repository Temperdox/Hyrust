// The app, first part: the files pages, searching, the viewer, details, tags.
export default (h) => {
  const cell = (i) => h.at({ nth: [".cell", i] });
  const search = async (text) => { await h.click({ slot: ".search-panel .entry input" }); await h.ev(`G.slot().querySelector('.search-panel .entry input').focus()`); await h.typeKeys(text); await h.sleep(700); };
  return {
    async "app-overview"() {
      await h.go(h.APP + "/", 4000);
      await h.rail("archive"); await h.sleep(1800);
      const c = await cell(5); await h.mouse(c.x, c.y); await h.sleep(1500);
      await h.shot("app-overview", [
        { q: "nav.rail", n: 1, pad: 2 }, { q: ".topbar .tabs", n: 2 }, { q: { slot: ".search-panel" }, n: 3, pad: 3 }, { q: { slot: ".taglist-panel" }, n: 4, pad: 3 },
        { q: { slot: ".preview-panel" }, n: 5, pad: 3 }, { q: { slot: ".content" }, n: 6, pad: 3, where: "tr" }, { q: ".statusbar", n: 7, pad: 2, where: "tr" }]);
    },
    async "app-rail"() {
      const tips = ["files:", "inbox", "archive", "trash", "subscriptions", "downloader", "duplicates", "low quality", "statistics", "agents", "accounts", "audit", "settings"];
      await h.shot("app-rail", tips.map((tip, i) => ({ q: { tip }, n: i + 1, pad: 2, where: "tr" })), { clip: [0, 60, 420, 720] });
    },
    async "app-search"() {
      await h.rail("files:"); await h.sleep(1500);
      await search("drag");
      await h.shot("app-search-suggest", [{ q: { slot: ".search-panel .entry input" }, n: 1 }, { q: ".suggestions.floating", n: 2 }], { clip: [80, 90, 900, 480] });
      await h.press("Enter", "Enter", 13); await h.sleep(900);
      await search("system:width>1500"); await h.press("Enter", "Enter", 13); await h.sleep(900);
      await search("-night"); await h.press("Enter", "Enter", 13); await h.sleep(1200);
      await h.ev(`document.activeElement.blur()`); await h.mouse(900, 880, "move"); await h.sleep(400);
      await h.shot("app-search-terms", [{ q: { slot: ".search-panel .predicates" }, n: 1 }, { q: { slot: ".sort-row" }, n: 2 }, { q: { nth: [".search-panel .row", 1] }, n: 3 }, { q: ".statusbar-text", n: 4, where: "tr" }, { q: { slot: ".search-panel .section-head button" }, n: 5, where: "tr" }]);
    },
    async "app-taglist"() {
      await h.click({ text: "count" }); await h.sleep(700);
      await h.shot("app-taglist", [{ q: { slot: ".taglist-panel .seg" }, n: 1 }, { q: { slot: ".taglist-panel .head-tools input" }, n: 2, where: "tr" }, { q: { nth: [".taglist .item .tag", 1] }, n: 3 }, { q: { nth: [".taglist .item .x", 2] }, n: 4, where: "tr" }], { clip: { slot: ".taglist-panel" }, margin: 26 });
      await h.click({ text: "default" });
    },
    async "app-select"() {
      await h.rail("inbox"); await h.sleep(1800);
      const a = await cell(0), b = await cell(1), c = await cell(6);
      await h.mouse(a.x, a.y); await h.send("Input.dispatchMouseEvent", { type: "mousePressed", x: b.x, y: b.y, button: "left", clickCount: 1, modifiers: 2 }); await h.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: b.x, y: b.y, button: "left", clickCount: 1, modifiers: 2 });
      await h.send("Input.dispatchMouseEvent", { type: "mousePressed", x: c.x, y: c.y, button: "left", clickCount: 1, modifiers: 2 }); await h.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: c.x, y: c.y, button: "left", clickCount: 1, modifiers: 2 });
      await h.sleep(500); await h.mouse(c.x + 40, c.y + 30, "click", "right"); await h.sleep(700);
      await h.shot("app-select-menu", [{ q: { tip: "inbox" }, n: 1, where: "tr" }, { q: { nth: [".cell.selected", 0] }, n: 2 }, { q: ".context-menu", n: 3, where: "tr" }, { q: ".statusbar-text", n: 4, where: "tr" }]);
      await h.esc(); await h.mouse(1000, 885); await h.sleep(300);
    },
    async "app-viewer"() {
      await h.rail("archive"); await h.sleep(1500);
      const c = await cell(6); await h.mouse(c.x, c.y, "double"); await h.sleep(2500);
      await h.shot("app-viewer", [{ q: { slot: ".viewer .stage" }, n: 1, pad: -6 }, { q: { slot: ".taglist-panel" }, n: 2, pad: 3 }, { q: { nth: [".viewer-bar span", 0] }, n: 3 }, { q: { nth: [".viewer-bar span", 1] }, n: 4 }, { q: [{ nth: [".viewer-bar button", 0] }, { nth: [".viewer-bar button", 2] }], n: 5, where: "tr" }]);
      await h.esc();
    },
    async "app-details"() {
      await h.rail("files:"); await h.sleep(1200);
      // clear what the search scene left
      for (let i = 0; i < 4; i++) { const x = await h.at({ slot: ".search-panel .predicates li button" }); if (!x) break; await h.mouse(x.x, x.y); await h.sleep(400); }
      await search("mood:calm"); await h.press("Enter", "Enter", 13); await h.sleep(1500);
      await h.ev(`document.activeElement.blur()`);
      const c = await cell(0); await h.mouse(c.x, c.y); await h.sleep(600);
      await h.ev(`window.dispatchEvent(new KeyboardEvent('keydown',{key:'F2',bubbles:true}))`); await h.sleep(1500);
      await h.shot("app-details", [{ q: ".file-details .hash-rows", n: 1 }, { q: { nth: [".file-details .tag-service", 0] }, n: 2 }, { q: ".file-details .note-edit", n: 3 }, { q: ".file-details .url-list", n: 4 }]);
      await h.esc();
      await h.ev(`window.dispatchEvent(new KeyboardEvent('keydown',{key:'F3',bubbles:true}))`); await h.sleep(1500);
      
      await h.shot("app-manage-tags", [{ q: ".dialog .seg, .dialog .tabs, .dialog .dialog-head + div", n: 1 }, { q: ".dialog input", n: 2 }, { q: ".dialog ul li, .dialog .listbox > *", n: 3, where: "tr" }]);
      await h.esc();
    },
    async "app-arrange"() {
      await h.rail("archive"); await h.sleep(1500);
      await h.click({ slot: ".sort-row .arrange" }); await h.sleep(800);
      await h.shot("app-arrange", [{ q: { slot: ".sort-row .arrange" }, n: 1 }, { q: { slot: ".arrange-hint" }, n: 2 }, { q: { nth: [".cell", 1] }, n: 3 }]);
      await h.click({ slot: ".sort-row .arrange" });
    },
    async "app-trash"() {
      await h.rail("trash"); await h.sleep(1500);
      const t = await h.at({ tip: "trash" }); await h.mouse(t.x, t.y, "click", "right"); await h.sleep(700);
      await h.shot("app-trash", [{ q: { tip: "trash" }, n: 1, where: "tr" }, { q: ".context-menu", n: 2, where: "tr" }], { clip: [0, 60, 900, 520] });
      await h.esc(); await h.mouse(1000, 885);
    },
  };
};
