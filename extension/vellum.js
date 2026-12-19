// Hyrust companion: Vellum's save button on story pages (AO3, SoFurry,
// FurAffinity, Inkbunny). Carried over from the old Vellum extension
// (1.12.1) when Vellum moved into Hyrust on 2026-12-15: the parsers are
// as they were; what they send goes to Hyrust's /vellum routes, through
// the companion's background with its Hyrust address and key.
//
// What follows is the old extension's own description.
//
// Model (unchanged since v1.0.4): a click sends ONLY the chapter you are
// looking at, tagged with a stable `ckey`, and the server merges it into the
// work by `source_url`. Never a bulk fetch of the whole work - the automatic
// full-work fetch was abandoned because AO3's adult interstitial kept coming
// back instead of the story, silently reducing multi-chapter works to one.
//
// Deliberately never logs story text or tags. Diagnostics are counts only.

(() => {
  "use strict";

  const $ = (sel, root = document) => root.querySelector(sel);
  // `root` takes any document, including one DOMParser built from fetched
  // markup - that is how the AO3 profile is read.
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const txt = (el) => (el ? el.textContent.replace(/\s+/g, " ").trim() : "");
  const num = (s) => {
    const m = String(s || "").replace(/,/g, "").match(/\d+/);
    return m ? parseInt(m[0], 10) : 0;
  };
  const abs = (u) => {
    if (!u) return "";
    if (u.startsWith("//")) return location.protocol + u;
    try {
      return new URL(u, location.href).href;
    } catch {
      return "";
    }
  };
  const esc = (s) => String(s).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  // to the companion's background, whose answers to these are Vellum's
  const bg = (type, payload = {}) => chrome.runtime.sendMessage(Object.assign({ type: "vellum-" + type }, payload));

  // Downloaded story files are handed to the server as bytes + MIME; turning
  // text into paragraphs is its job (file_to_html), not this script's.

  // ------------------------------------------------------------------ AO3 ---

  function ao3WorkId() {
    const m = location.pathname.match(/\/works\/(\d+)/);
    return m ? m[1] : "";
  }

  // One profile fetch per pseud per session. Sending several chapters of the
  // same work must not mean several requests to the same page.
  const ao3Icons = new Map();

  /**
   * The author's icon, read off their pseud page.
   *
   * Two reasons this cannot be done from the work page. It carries no author
   * icon at all, and the one `img.icon` it does carry is the reader's own
   * avatar in the greeting bar - storing that would give every author the
   * picture of whoever happened to be signed in.
   *
   * The pseud page has the same trap: two `img.icon`, the first of them the
   * greeting again. So anything inside the site header is excluded outright
   * rather than trusting document order.
   */
  async function ao3AuthorIcon(pseudUrl) {
    if (!pseudUrl) return "";
    if (ao3Icons.has(pseudUrl)) return ao3Icons.get(pseudUrl);
    ao3Icons.set(pseudUrl, "");                 // a failure must not refetch

    const r = await bg("fetchText", { url: pseudUrl });
    if (!r || !r.ok) {
      console.log(`[Vellum] AO3 profile unavailable (${(r && r.status) || "?"})`);
      return "";
    }
    const doc = new DOMParser().parseFromString(r.text, "text/html");
    const header = doc.querySelector("#greeting, #header, header.region");
    const icon = $$("img.icon", doc).find((i) => !(header && header.contains(i)));
    // Parsed detached, so its relative URLs resolve against nothing; they have
    // to be resolved against the profile they came from, not against this page.
    let src = "";
    if (icon) {
      try {
        src = new URL(icon.getAttribute("src") || "", pseudUrl).href;
      } catch {
        src = "";
      }
    }
    ao3Icons.set(pseudUrl, src);
    console.log(`[Vellum] AO3 author icon ${src ? "found" : "not on the profile"}`);
    return src;
  }

  async function parseAO3() {
    const id = ao3WorkId();
    if (!id) return null;

    // The chapter <select> is the only reliable source of position; the URL
    // gives the stable id. Single-chapter works have neither, hence "1"/0.
    const sel = $("#selected_id");
    const fromUrl = location.pathname.match(/\/chapters\/(\d+)/);
    const ckey = fromUrl ? fromUrl[1] : sel && sel.value ? String(sel.value) : "1";
    let idx = 0;
    if (sel) {
      const opts = Array.from(sel.options);
      const at = opts.findIndex((o) => String(o.value) === String(ckey));
      idx = at >= 0 ? at : 0;
    }

    // dd.kudos lives in a nested dl.stats, so query document-wide rather than
    // from the work-meta block - scoping it there was the old mis-read.
    const body =
      $("#chapters div.userstuff[role='article']") ||
      $("#chapters .userstuff[role='article']") ||
      $("#chapters .userstuff") ||
      $("div.userstuff");

    const authors = $$("h3.byline a[rel='author']");
    const chapTitle = txt($("#chapters .chapter .title")) || txt($("#chapters .title"));

    // One extra request, to the first author's profile. The byline link is
    // already the pseud page, so there is nothing to construct.
    const icon = await ao3AuthorIcon(
      authors[0] ? abs(authors[0].getAttribute("href")) : ""
    );

    return {
      site: "ao3",
      source_url: `https://archiveofourown.org/works/${id}`,
      source_id: id,
      title: txt($("h2.title.heading")),
      author: authors.map(txt).join(", "),
      author_url: authors[0] ? abs(authors[0].getAttribute("href")) : "",
      description: txt($(".summary .userstuff")),
      description_html: $(".summary .userstuff") ? $(".summary .userstuff").innerHTML : "",
      score: num(txt($("dd.kudos"))),
      rating: txt($("dd.rating .tag")),
      published_at: txt($("dd.published")),
      tags: $$("dd.fandom .tag, dd.warning .tag, dd.relationship .tag, dd.character .tag, dd.freeform .tag, dd.category .tag").map(txt),
      author_avatar_url: icon,
      chapters: [
        {
          ckey,
          idx,
          title: chapTitle.replace(/^Chapter\s+\d+\s*:?\s*/i, "") || chapTitle,
          content: body ? body.innerHTML : "",
        },
      ],
      _diag: {
        chapterCount: sel ? sel.options.length : 1,
        bodyChars: body ? body.innerHTML.length : 0,
        icon: Boolean(icon),
      },
    };
  }

  // -------------------------------------------------------------- SoFurry ---

  /**
   * Canonical work identity: `https://sofurry.com/s/<slug>`.
   *
   * The slug is alphanumeric ("7ejdNyrn"), NOT numeric - matching \d+ against
   * it silently captures the leading digit and yields a different story. The
   * canonical link is authoritative; the URL bar and the download link (which
   * carries the same slug) are fallbacks.
   */
  const SF_PAT = /sofurry\.com\/(?:s|view|story|submission)\/([A-Za-z0-9_-]+)/;

  function sofurryKey() {
    const canon = $("link[rel='canonical']");
    const og = $("meta[property='og:url']");
    const candidates = [
      canon && canon.getAttribute("href"),
      og && og.getAttribute("content"),
      location.href,
    ];
    for (const c of candidates) {
      const m = c && c.match(SF_PAT);
      if (m) return { id: m[1], url: `https://sofurry.com/s/${m[1]}` };
    }
    const dl = $("a[href*='/api/submission-download/']");
    const m = dl && (dl.getAttribute("href") || "").match(/submission-download\/([A-Za-z0-9_-]+)/);
    return m ? { id: m[1], url: `https://sofurry.com/s/${m[1]}` } : null;
  }

  /**
   * The author link, skipping the commenter links further down. Hrefs are
   * absolute (`https://sofurry.com/u/name`), so an "^=/u/" match finds nothing.
   */
  function sofurryAuthorEl() {
    const comments = $("#comments, [id*='comment'], [class*='comment']");
    const links = $$("a[href*='/u/']").filter((a) => !(comments && comments.contains(a)));
    // The first two are the avatar links (no text); the one carrying the
    // display name is what we want.
    return links.find((a) => txt(a)) || links[0] || null;
  }

  /**
   * The author's blurb under the title.
   *
   * Deliberately NOT og:description. SoFurry puts its adult-content
   * interstitial there - the literal string "This link contains adult
   * content." - so every story saved before v1.4.0 carries that as its
   * summary rather than anything the author wrote.
   *
   * Matched on `uc-links` and the muted foreground, not the full Tailwind
   * class list, which changes whenever the site is restyled. Comments render
   * `.prose` too, so they are excluded the same way the author link is.
   */
  const SF_INTERSTITIAL = /this link contains adult content/i;

  function sofurryDescriptionEl() {
    const comments = $("#comments, [id*='comment']");
    const outside = (el) => !(comments && comments.contains(el));
    const exact = $$("div.uc-links.text-muted-foreground.prose").filter(outside);
    return exact[0] || $$(".uc-links").filter(outside)[0] || null;
  }

  async function parseSoFurry() {
    const key = sofurryKey();
    if (!key) return null;
    const { id, url: source_url } = key;

    const authorEl = sofurryAuthorEl();
    let author = txt(authorEl);

    // The <h1 class="sr-only"> reads literally "Title by Author"; strip the
    // trailing author (and the site suffix) rather than storing it in the title.
    let title = txt($("h1.sr-only")) || document.title;
    title = title.replace(/\s+-\s+SoFurry\s*$/i, "").trim();
    if (!author) {
      const m = title.match(/\s+by\s+(.+)$/i);
      if (m) author = m[1].trim();
    }
    if (author) title = title.replace(new RegExp(`\\s+by\\s+${esc(author)}\\s*$`, "i"), "").trim();

    const descEl = sofurryDescriptionEl();
    const ogEl = $("meta[property='og:description']") || $("meta[name='description']");
    const ogDesc = ogEl ? (ogEl.getAttribute("content") || "").trim() : "";
    // og: is a fallback only, and only when it is not the interstitial - storing
    // that placeholder is worse than storing nothing.
    const description = txt(descEl) || (SF_INTERSTITIAL.test(ogDesc) ? "" : ogDesc);

    // The story body is not in the initial DOM - SoFurry is a Next.js SPA that
    // hydrates it client-side, which is why a saved page has no story in it.
    // The submission-download file is same-origin and authoritative.
    // Fetch as BYTES, not text. The endpoint serves whatever the author
    // uploaded - frequently a PDF or an EPUB - and calling .text() on those
    // decodes binary as UTF-8, storing mojibake with embedded NULs. Sending
    // file_b64 + the MIME lets the server route it to the right extractor.
    let content = "";
    let fileB64 = null;
    let fileMime = "";
    const dl = $("a[href*='/api/submission-download/']");
    if (dl) {
      const r = await bg("fetchBinary", { url: abs(dl.getAttribute("href")) });
      if (r && r.ok) {
        fileB64 = r.b64;
        fileMime = r.mime || "";
        console.log(`[Vellum] SoFurry download ok: ${r.bytes} bytes ${fileMime}`);
      } else {
        console.log(`[Vellum] SoFurry download failed: ${(r && r.status) || "?"}`);
      }
    }
    if (!fileB64) {
      // Fallback: the biggest .prose that is not inside the comments block.
      // Rarely the story - on this site .prose is usually just the description
      // plus each comment - but better than storing nothing.
      const comments = $("#comments, [id*='comment']");
      const best = $$(".prose")
        .filter((el) => !(comments && comments.contains(el)))
        .sort((a, b) => b.innerHTML.length - a.innerHTML.length)[0];
      content = best ? best.innerHTML : "";
      console.log(`[Vellum] SoFurry fell back to .prose: ${content.length} chars`);
    }

    // Avatars are no longer on sofurryfiles.com - they are plain <img> inside
    // the author's own /u/ link, which is also how we tell this author's avatar
    // apart from every commenter's.
    const href = authorEl ? authorEl.getAttribute("href") : "";
    const slug = (href.match(/\/u\/([^/?#]+)/) || [])[1] || "";
    let avatarEl = null;
    if (slug) {
      const link = $$("a[href*='/u/']").find(
        (a) => (a.getAttribute("href") || "").includes(`/u/${slug}`) && a.querySelector("img")
      );
      if (link) avatarEl = link.querySelector("img");
    }
    if (!avatarEl && author) {
      avatarEl = $$("img").find((i) => (i.getAttribute("alt") || "").trim() === author) || null;
    }

    // Likes are the score. The bar renders a mobile and a desktop copy of the
    // button plus inactive ones reading 0, so take the largest.
    const score = Math.max(
      0,
      ...$$("button[aria-label='Like'], a[aria-label='Like']").map((b) => num(txt(b)))
    );

    // Tag links are /browse?q=tag%3AName - not "tag=", which matches nothing.
    const tags = Array.from(
      new Set(
        $$("a[href*='q=tag']")
          .map((a) => {
            const m = decodeURIComponent(a.getAttribute("href") || "").match(/q=tag:([^&]+)/i);
            return m ? m[1].trim() : "";
          })
          .filter(Boolean)
      )
    );

    const time = $("time[datetime]");

    return {
      site: "sofurry",
      source_url,
      source_id: id,
      title,
      author,
      author_url: href ? abs(href) : "",
      description,
      description_html: descEl ? descEl.innerHTML : "",
      score,
      rating: txt($("[class*='rating'], [aria-label='Rating']")),
      published_at: time ? time.getAttribute("datetime") : "",
      tags,
      author_avatar_url: avatarEl ? abs(avatarEl.getAttribute("src")) : "",
      // Single-chapter site: the work URL is also the chapter key.
      chapters: [
        fileB64
          ? { ckey: source_url, idx: 0, title, file_b64: fileB64, file_mime: fileMime }
          : { ckey: source_url, idx: 0, title, content },
      ],
      _diag: {
        via: fileB64 ? `file(${fileMime || "?"})` : "prose",
        desc: descEl ? "block" : description ? "og" : "none",
        bodyChars: content.length,
        tags: tags.length,
        score,
        avatar: Boolean(avatarEl),
      },
    };
  }

  // --------------------------------------------------------------- Inkbunny ---
  //
  // Inkbunny is old table markup with almost no semantic classes, so nearly
  // everything below is anchored on something FUNCTIONAL - an id the page's own
  // JavaScript uses, a link shape, or a visible label - rather than on a class
  // that exists only to style something and could be renamed at any time.
  //
  // The good news is that the whole story is already in the page. Inkbunny
  // paginates it with ~200 absolutely-positioned marker divs and a row of page
  // buttons, all of which are client-side: the text itself is one <span> inside
  // `#storysectionbar` and never needs a second request.

  const IB_S = /inkbunny\.net\/s\/(\d+)/;
  // Comment threads and the site chrome both contain user links and avatars,
  // and every one of them belongs to somebody who is not the author.
  const IB_NOT_SUBMISSION = "[class*='widget_commentsList'], .mainnavigation, ul.dropdown";
  /* A link to somebody's profile: `/name`, or `/gallery/name` for their gallery,
     absolute or not. Group 1 tells the two apart, group 2 is the name. */
  const IB_PROFILE =
    /^(?:https?:\/\/(?:www\.)?inkbunny\.net)?\/(gallery\/)?([A-Za-z0-9_-]{2,24})\/?$/;

  function ibId() {
    const canon = $("link[rel='canonical']") || $("meta[property='og:url']");
    const href = canon ? canon.getAttribute("href") || canon.getAttribute("content") || "" : "";
    const m = href.match(IB_S) || location.href.match(IB_S);
    if (m) return m[1];
    // The favourite widget carries the submission id for its own requests.
    const inp = $("#fav-submission-id");
    return inp ? (inp.value || "").trim() : "";
  }

  /**
   * The submission's author.
   *
   * There is no class that marks them - `widget_userNameSmall` is worn by the
   * SIGNED-IN user's links, not the author's, which is a trap worth naming.
   * What separates them is the gallery link: the submission header links the
   * author both as `/name` and as `/gallery/name`, and nobody else on the page
   * gets a gallery link. Site chrome and comments are excluded first so a
   * commenter can never win.
   */
  function ibAuthorName() {
    const kinds = new Map();
    for (const a of $$("a[href]")) {
      if (a.closest(IB_NOT_SUBMISSION)) continue;
      const m = (a.getAttribute("href") || "").match(IB_PROFILE);
      if (!m) continue;
      const name = m[2];
      if (!kinds.has(name)) kinds.set(name, new Set());
      kinds.get(name).add(m[1] ? "gallery" : "profile");
    }
    for (const [name, seen] of kinds) {
      if (seen.has("gallery") && seen.has("profile")) return name;
    }
    // Nothing paired: the canonical URL embeds the author between the page
    // number and the title slug (`/s/123-p1-name-writing-document-title`).
    const canon = $("link[rel='canonical']");
    const slug = canon ? (canon.getAttribute("href") || "").match(/\/s\/\d+-p\d+-([A-Za-z0-9_-]+)/) : null;
    return slug ? slug[1] : "";
  }

  /**
   * The author's own icon.
   *
   * Anchored on the link AROUND the image rather than on the image itself:
   * Inkbunny wraps each user icon in an `<a>` pointing at that user's profile,
   * so the href states whose face it is. `alt` carries the name too, but that
   * is a convenience attribute where the link is structure.
   *
   * Returns nothing rather than guessing when the author is unknown. The page
   * also carries the SIGNED-IN reader's icon, it is 20px, and it comes FIRST -
   * so "the first user icon outside the comments", which is what this used to
   * fall back to, quietly stamps your own face onto every story you save.
   */
  function ibAvatarEl(author) {
    if (!author) return null;
    for (const a of $$("a[href]")) {
      if (a.closest(IB_NOT_SUBMISSION)) continue;
      const m = (a.getAttribute("href") || "").match(IB_PROFILE);
      // The gallery link is the same person but wraps text, not the icon.
      if (!m || m[1] || m[2] !== author) continue;
      const img = a.querySelector("img");
      if (img) return img;
    }
    return null;
  }

  /**
   * The description, found by what it SAYS rather than by where it sits.
   *
   * Inkbunny's boxes are all `elephant_*` divs with no id, so a positional
   * selector would be guesswork. The page publishes the description in its own
   * `<meta name=description>`, so that text is used as a needle to find the
   * tightest element holding it - which is the description block, with its
   * markup intact.
   */
  function ibDescriptionEl() {
    const meta = $("meta[name='description']") || $("meta[property='og:description']");
    const flat = (s) => (s || "").replace(/\s+/g, " ").trim();
    const needle = flat(meta ? meta.getAttribute("content") : "").slice(0, 30);
    if (needle.length < 12) return null;
    let best = null;
    for (const el of $$("div, span, td")) {
      if (el.closest("#storysectionfoo")) continue;     // the story is not the description
      if (!flat(el.textContent).includes(needle)) continue;
      if (!best || el.textContent.length < best.textContent.length) best = el;
    }
    return best;
  }

  /**
   * One of the numbers in the Stats box, which is a column of one-line divs:
   * "Stats", "20 views", "0 favorites", "0 comments".
   */
  function ibStat(label) {
    const re = new RegExp(`^([\\d,]+)\\s+${label}`, "i");
    for (const d of $$("div")) {
      if (d.children.length) continue;                   // the leaf, not a wrapper
      const m = txt(d).match(re);
      if (m) return num(m[1]);
    }
    return 0;
  }

  /**
   * The story body, rebuilt as paragraphs.
   *
   * Inkbunny stores a story as ONE <span> with `<br><br>` between paragraphs.
   * Left that way it reads as a single wall of text - no paragraph spacing, and
   * nothing for the reader's drop cap to attach to.
   *
   * The split happens over DOM nodes rather than with a regex across the HTML,
   * because a regex would cut straight through any inline tag that spans a
   * break and hand the server unbalanced markup. Cloning whole nodes cannot do
   * that. A single <br> is a line break the author meant; two or more is a
   * paragraph.
   */
  // A line that stops on terminal punctuation finished a sentence; one that
  // does not was cut off in the middle of it.
  const IB_SENTENCE_END = /[.!?…”’"')\]]["'”’)\]]*\s*$/;

  /**
   * What does a SINGLE <br> mean in this document?
   *
   * Inkbunny turns every newline in the uploaded document into a <br>, and
   * authors use newlines two incompatible ways:
   *
   *   "paragraph" - one newline ends a paragraph. A single <br> must become a
   *                 real <p> or the story arrives as one unbroken slab.
   *   "wrap"      - the document was hard-wrapped at a column by the author's
   *                 editor. Those breaks are not structure, and keeping them
   *                 ladders the story down the page in short ragged lines at
   *                 somebody else's measure.
   *
   * Line LENGTH does not separate the two, which is worth recording because it
   * looks like it should: the story measured here has a median line of 71
   * characters, which reads as a column until you notice the lines run up to
   * 596 and that the short ones are all dialogue.
   *
   * What does separate them is where the line stops. A column break lands
   * mid-sentence most of the time, because sentences are longer than a line.
   * A paragraph break almost never does. In the measured story 87.5% of single
   * breaks land on terminal punctuation - it is paragraphs, decisively.
   *
   * Judged over the whole document, because a document was written one way or
   * the other and a per-break guess is wrong in both directions.
   */
  function ibBreakStyle(singles) {
    if (singles.length < 8) return "paragraph";
    const mid = singles.filter((line) => !IB_SENTENCE_END.test(line)).length / singles.length;
    return mid > 0.4 ? "wrap" : "paragraph";
  }

  function ibBody() {
    const src = $("#storysectionbar");
    if (!src) return "";
    const isBr = (n) => n.nodeType === 1 && n.tagName === "BR";
    const blank = (n) => n.nodeType === 3 && !n.nodeValue.trim();
    // The span is a wrapper, not content - walk what is inside it.
    const host = src.firstElementChild && src.children.length === 1 ? src.firstElementChild : src;
    const nodes = Array.from(host.childNodes);

    // First pass: collect the lines that a SINGLE break ends. Where those lines
    // stop is what says whether the breaks are structure or wrapping.
    const singles = [];
    let buf = "";
    for (let i = 0; i < nodes.length; i++) {
      if (!isBr(nodes[i])) {
        buf += nodes[i].textContent;
        continue;
      }
      let run = 0;
      let j = i;
      while (j < nodes.length && (isBr(nodes[j]) || blank(nodes[j]))) {
        if (isBr(nodes[j])) run++;
        j++;
      }
      if (run === 1 && buf.trim()) singles.push(buf.trim());
      buf = "";
      i = j - 1;
    }
    const wrapped = ibBreakStyle(singles) === "wrap";

    const out = document.createElement("div");
    let para = document.createElement("p");
    const flush = () => {
      if (txt(para) || para.querySelector("img")) out.appendChild(para);
      para = document.createElement("p");
    };

    for (let i = 0; i < nodes.length; i++) {
      if (!isBr(nodes[i])) {
        para.appendChild(nodes[i].cloneNode(true));
        continue;
      }
      // Count the run, stepping over whitespace-only text: a blank line is
      // still a blank line when the markup puts a newline inside it.
      let run = 0;
      let j = i;
      while (j < nodes.length && (isBr(nodes[j]) || blank(nodes[j]))) {
        if (isBr(nodes[j])) run++;
        j++;
      }
      // A blank line always ends a paragraph. A single break ends one too,
      // unless the document turned out to be hard-wrapped - in which case it is
      // a wrap, and the line is rejoined so the reader can set its own measure.
      if (run >= 2 || !wrapped) flush();
      else para.appendChild(document.createTextNode(" "));
      i = j - 1;
    }
    flush();
    return out.innerHTML;
  }

  function parseInkbunny() {
    const id = ibId();
    if (!id) return null;
    const source_url = `https://inkbunny.net/s/${id}`;

    const author = ibAuthorName();
    const avatarEl = ibAvatarEl(author);
    const descEl = ibDescriptionEl();

    // The nav h1 is the site's own wordmark; the submission's title is the one
    // inside the header table.
    const titleEl = $$("h1").find(
      (h) => !h.classList.contains("inkbunny_navigation") && h.closest("table")
    );

    // "Rating: General" as one line. Anchored at the start so an outer wrapper,
    // which has other text ahead of it, cannot match instead.
    const ratingEl = $$("div").find((d) => /^Rating:\s*(General|Mature|Adult)\b/i.test(txt(d)));
    const dateEl = $("#submittime_exact");

    // Inkbunny prints the keyword list TWICE, once above the story and once
    // below, so the same tag arrives twice unless it is keyed by its id.
    const byId = new Map();
    for (const a of $$("a[href*='keyword_id=']")) {
      const k = (a.getAttribute("href") || "").match(/keyword_id=(\d+)/);
      const name = txt(a);
      if (k && name && !byId.has(k[1])) byId.set(k[1], name);
    }
    const tags = Array.from(byId.values());

    const content = ibBody();
    const score = ibStat("favou?rites?");

    return {
      site: "inkbunny",
      source_url,
      source_id: id,
      title: txt(titleEl) || document.title.replace(/\s+by\s+.*$/i, "").trim(),
      author,
      author_url: author ? `https://inkbunny.net/${author}` : "",
      description: txt(descEl),
      description_html: descEl ? descEl.innerHTML : "",
      score,
      rating: ratingEl ? txt(ratingEl).replace(/^Rating:\s*/i, "") : "",
      published_at: txt(dateEl),
      tags,
      author_avatar_url: abs(avatarEl ? avatarEl.getAttribute("src") : ""),
      // A submission is one document: its own URL is the chapter key, the same
      // shape SoFurry and FurAffinity use.
      chapters: [{ ckey: source_url, idx: 0, title: txt(titleEl), content }],
      _diag: {
        bodyChars: content.length,
        paragraphs: (content.match(/<p>/g) || []).length,
        author: Boolean(author),
        avatar: Boolean(avatarEl),
        desc: Boolean(descEl),
        tags: tags.length,
        score,
      },
    };
  }

  // ------------------------------------------------------------ FurAffinity ---

  function faId() {
    const m = location.pathname.match(/\/view\/(\d+)/);
    return m ? m[1] : "";
  }

  /**
   * A labelled number from the stats strip.
   *
   * The strip is a row of unlabelled divs, each `<div><div>87</div>
   * <div class="highlight">Favorites</div></div>`, so the label is the only
   * way in - the old `.stats-container .favorites` no longer exists, and
   * taking the first number in the strip would have read Views (2,173 on the
   * page this was checked against) as the score.
   */
  function faStat(label) {
    const tag = $$(".submission-page-stats .highlight").find(
      (el) => txt(el).toLowerCase() === label
    );
    return tag ? num(txt(tag.parentElement)) : 0;
  }

  /* Every document format FurAffinity accepts goes through ONE viewer.
     pageid-submission.js builds `/route/document_viewer?upload_id=N` in an
     iframe for pdf, txt, rtf and docx alike and only varies the class it puts
     on it - `c-txtViewer`, `c-pdfViewer` and so on. Matching `c-pdfViewer`
     alone, as this did until 1.11, meant text submissions never reached the
     capture workaround at all and always fell through to "download it
     yourself". ODT is the exception: it is drawn to a canvas by odf.js, from
     the same file URL. */
  const FA_VIEWER =
    "iframe.c-pdfViewer, iframe.c-txtViewer, iframe.c-rtfViewer, iframe.c-docxViewer," +
    "iframe[src*='/route/document_viewer']";

  /**
   * What the page itself knows about the story document.
   *
   * FurAffinity puts the whole description on the script tag that builds the
   * viewer - content type, extension, upload id and the exact file URL - so
   * this is read rather than inferred. The download link is a fallback only:
   * it advertises a different path for identical bytes
   * (/download/art/u/stories/ID/NAME against /art/u/stories/NAME), and an
   * inexact URL is a missed capture.
   */
  function faDocument() {
    const s = $("script[data-content-url]");
    const attr = (k) => (s ? (s.getAttribute(k) || "").trim() : "");
    let url = abs(attr("data-content-url"));
    let ext = attr("data-content-extension").toLowerCase();

    if (!url) {
      // No script tag (older markup, or a submission that is not a document).
      // The viewer still names its own source, and the download link after it.
      try {
        const inner = $(FA_VIEWER) && $(FA_VIEWER).contentDocument;
        const el = inner && inner.querySelector("[data-file-url]");
        if (el) url = abs(el.getAttribute("data-file-url"));
      } catch {
        /* not reachable from here after all */
      }
      const dl = $("a[href*='/download/']") || $(".download a");
      if (!url && dl) url = abs(dl.getAttribute("href"));
    }

    const name = (url.split("?")[0].split("/").pop() || "");
    if (!ext) ext = (name.split(".").pop() || "").toLowerCase();
    return { url, ext, name, uploadId: attr("data-content-id") };
  }

  /**
   * The story file, as {b64, mime}.
   *
   * Same shape as the avatar, and for the same reason: FurAffinity answers the
   * page's own request for this document and 403s any request the extension
   * makes for it. So the first and only route that works here is reading what
   * the viewer already pulled down. The fetches stay behind it because they are
   * what works everywhere else.
   */
  /** Bytes -> base64, in the chunks btoa can actually take. */
  function b64OfBytes(bytes) {
    let s = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(s);
  }

  /** Wait for the viewer iframe to have a document in it, or give up. */
  async function faViewerDoc(ms = 6000) {
    const until = Date.now() + ms;
    for (;;) {
      const frame = $(FA_VIEWER);
      try {
        const inner = frame && frame.contentDocument;
        if (inner && inner.body && inner.body.childElementCount) return inner;
      } catch {
        return null;            // cross-origin after all; nothing to read here
      }
      if (Date.now() > until) return null;
      await new Promise((r) => setTimeout(r, 200));
    }
  }

  /**
   * The story as the viewer iframe has already rendered it.
   *
   * This is the route that makes text submissions work at all. The iframe is
   * `/route/document_viewer` on www.furaffinity.net - the SAME origin as the
   * page, and not the file host that Cloudflare guards - and it is sandboxed
   * `allow-same-origin`, so its document is readable from here. FurAffinity
   * has already done the fetch that we are not allowed to do, and the result
   * is sitting in the DOM.
   *
   * Never used for PDFs: pdf.js paints a .textLayer of absolutely-positioned
   * spans, which is a rendering rather than the document, and the server's PDF
   * extractor does a far better job from the real bytes.
   */
  async function faViewerContent() {
    const inner = await faViewerDoc();
    if (!inner) throw new Error("viewer not readable");
    if (inner.querySelector("#viewerContainer, .textLayer, #outerContainer")) {
      throw new Error("pdf viewer - use the bytes");
    }
    // A .txt is served into a <pre>. Handing that back as text/plain bytes puts
    // it through the server's own paragraph pass, which is the same treatment
    // a file you uploaded by hand would get.
    const pre = inner.querySelector("pre");
    if (pre && pre.textContent.trim().length > 40) {
      const bytes = new TextEncoder().encode(pre.textContent);
      return { b64: b64OfBytes(bytes), mime: "text/plain", bytes: bytes.length };
    }
    // .rtf and .docx are rendered as real markup - keep it, minus the chrome.
    // Tried in order, NOT as one selector list: querySelector returns the first
    // match in document order, which is always <body> - and <body> drags in
    // whatever toolbar the viewer wraps the document in.
    const host = ["main", "article", ".content", "#content", "body"]
      .map((sel) => inner.querySelector(sel))
      .find(Boolean);
    if (!host) throw new Error("nothing rendered");
    const copy = host.cloneNode(true);
    copy.querySelectorAll("script, style, link, noscript").forEach((n) => n.remove());
    const html = copy.innerHTML.trim();
    if (copy.textContent.replace(/\s+/g, " ").trim().length < 40) {
      throw new Error("nothing readable rendered");
    }
    return { html };
  }

  /**
   * The story file, as {b64, mime} - or {html} when only the render is reachable.
   *
   * FurAffinity answers the page's own requests for a story document and 403s
   * every request this extension makes for one, so nothing here asks for the
   * file: it reads what the page already pulled down. The fetches stay at the
   * end because they are what works everywhere else.
   */
  async function faFileBytes(doc) {
    const url = doc.url;
    const fromBg = async (type, payload) => {
      const r = await bg(type, payload);
      if (!(r && r.ok)) {
        throw new Error(String((r && (r.status || r.error)) || "no response"));
      }
      return { b64: r.b64, mime: r.mime || "", bytes: r.bytes };
    };

    const reloadViewer = async () => {
      const frame = $(FA_VIEWER);
      if (!frame) throw new Error("no viewer to reload");
      const src = frame.getAttribute("src");
      await new Promise((resolve) => {
        let done = false;
        const finish = () => {
          if (!done) {
            done = true;
            resolve();
          }
        };
        frame.addEventListener("load", finish, { once: true });
        setTimeout(finish, 8000);
        frame.setAttribute("src", src);
      });
      await new Promise((r) => setTimeout(r, 400));
    };

    const routes = [
      ["captured", () => fromBg("captured", { url, kind: "file" })],
      ["reload", async () => {
        // Nothing held: make the viewer pull the document again so the filter
        // has something to tee. Its own request is the one FA answers.
        await reloadViewer();
        return fromBg("captured", { url, kind: "file" });
      }],
      // Only after the real bytes have been given a fair try, and never for a
      // PDF (faViewerContent refuses those itself).
      ["viewer", () => faViewerContent()],
      ["background", () => fromBg("fetchBinary", { url })],
      ["direct", () => {
        const alt = url.replace("/download/", "/");
        if (alt === url) throw new Error("no alternate path");
        return fromBg("fetchBinary", { url: alt });
      }],
    ];

    const tried = [];
    for (const [name, run] of routes) {
      try {
        const got = await run();
        if (got && (got.b64 || got.html)) {
          console.log(
            `[Vellum] FA file via ${name}: ${got.b64 ? `${got.bytes || "?"} bytes ${got.mime || ""}` : `${got.html.length} chars of rendered markup`}`
          );
          return got;
        }
        tried.push(`${name}=empty`);
      } catch (e) {
        tried.push(`${name}=${String((e && e.message) || e).slice(0, 40)}`);
      }
    }
    console.log(`[Vellum] FA file (.${doc.ext || "?"}): no route worked - ${tried.join(", ")}`);
    return null;
  }

  async function parseFA() {
    const id = faId();
    if (!id) return null;
    const source_url = `https://www.furaffinity.net/view/${id}/`;

    // The submission's author is the `Simple` block; every commenter further
    // down the page uses `c-usernameBlock__displayName` instead, so this one
    // needs no exclusion pass of its own.
    const nameEl = $("span.c-usernameBlockSimple__displayName");
    const authorLink = nameEl ? nameEl.closest("a[href]") : null;
    const author = txt(nameEl);
    const descEl = $(".submission-description");

    // FA's file host runs Cloudflare bot-fight and 403s any request this
    // extension makes - background and in-page alike, measured. What it does
    // answer is the page's own viewer, so those bytes are read out of that
    // request rather than asked for again. Import file remains the last resort
    // for stories with no viewer at all; the server treats a thin body as "not
    // yet imported".
    let content = "";
    let fileMime = "";
    let fileName = "";
    let fileB64 = null;
    const doc = faDocument();
    if (doc.url) {
      const got = await faFileBytes(doc);
      if (got && got.b64) {
        fileB64 = got.b64;
        fileMime = got.mime;
        // A .txt carries no magic number, so the name is the only thing that
        // tells the server which extractor to use.
        fileName = doc.name;
      } else if (got && got.html) {
        content = got.html;
      } else {
        content = "<p><em>FurAffinity blocked the file download. Use Import file on this story.</em></p>";
      }
    }

    const avatarEl = $("img.submission-user-icon.avatar") || $("img.submission-user-icon");
    // Scoped to the stats strip: the sidebar's journal links carry a
    // c-contentRating class too, and an unscoped match picks one of those.
    const ratingEl = $(".submission-page-stats [class*='c-contentRating--']");
    // Comments carry their own .popup_date, so read the one in the submission
    // header rather than whichever lands first in the document.
    const dateEl = $(".submission-description-header .popup_date");

    const ch = { ckey: source_url, idx: 0, title: txt($(".submission-title h2")) };
    if (fileB64) {
      ch.file_b64 = fileB64;
      ch.file_mime = fileMime;
      ch.file_name = fileName;
    } else {
      ch.content = content;
    }

    return {
      site: "furaffinity",
      source_url,
      source_id: id,
      title: txt($(".submission-title h2 p")) || txt($(".submission-title h2")) || document.title,
      author,
      author_url: authorLink ? abs(authorLink.getAttribute("href")) : "",
      description: txt(descEl),
      description_html: descEl ? descEl.innerHTML : "",
      score: faStat("favorites"),
      rating: txt(ratingEl),
      published_at: (dateEl && dateEl.getAttribute("title")) || txt(dateEl),
      // Every .tag-block also contains an "add tag" javascript: link, so match
      // on the search href rather than on the block.
      tags: $$(".submission-tags a[href*='/search/']").map(txt).filter(Boolean),
      author_avatar_url: abs(avatarEl ? avatarEl.getAttribute("src") : ""),
      chapters: [ch],
      _diag: {
        hasFile: Boolean(fileB64),
        fileMime: fileMime || "",
        author: Boolean(author),
        avatar: Boolean(avatarEl),
        tags: $$(".submission-tags a[href*='/search/']").length,
        score: faStat("favorites"),
      },
    };
  }

  // --------------------------------------------------------------- routing ---

  const HOST = location.hostname;
  const SITE = /archiveofourown\.org$/.test(HOST)
    ? "ao3"
    : /sofurry\.com$/.test(HOST)
    ? "sofurry"
    : /furaffinity\.net$/.test(HOST)
    ? "furaffinity"
    : /inkbunny\.net$/.test(HOST)
    ? "inkbunny"
    : null;
  if (!SITE) return;

  const PARSE = {
    ao3: parseAO3,
    sofurry: parseSoFurry,
    furaffinity: parseFA,
    inkbunny: parseInkbunny,
  }[SITE];

  /** Canonical work URL + chapter key, cheap enough to run on load. */
  function identity() {
    if (SITE === "ao3") {
      const id = ao3WorkId();
      if (!id) return null;
      const sel = $("#selected_id");
      const fromUrl = location.pathname.match(/\/chapters\/(\d+)/);
      return {
        url: `https://archiveofourown.org/works/${id}`,
        ckey: fromUrl ? fromUrl[1] : sel && sel.value ? String(sel.value) : "1",
      };
    }
    if (SITE === "sofurry") {
      const key = sofurryKey();
      return key ? { url: key.url, ckey: key.url } : null;
    }
    if (SITE === "inkbunny") {
      const id = ibId();
      if (!id) return null;
      const u = `https://inkbunny.net/s/${id}`;
      return { url: u, ckey: u };
    }
    const id = faId();
    if (!id) return null;
    const u = `https://www.furaffinity.net/view/${id}/`;
    return { url: u, ckey: u };
  }

  // ------------------------------------------------------------------ UI ----

  let storyId = null;

  const btn = document.createElement("button");
  btn.id = "vellum-send";
  btn.className = "vellum-btn";
  btn.type = "button";

  const pdfBtn = document.createElement("button");
  pdfBtn.id = "vellum-pdf";
  pdfBtn.className = "vellum-btn vellum-pdf";
  pdfBtn.type = "button";
  pdfBtn.title = "Attach a story file you downloaded in the browser (pdf, txt, rtf, doc, odt, epub)";
  pdfBtn.textContent = "Import file…";

  const wrap = document.createElement("div");
  wrap.id = "vellum-wrap";
  wrap.appendChild(btn);
  if (SITE === "furaffinity") wrap.appendChild(pdfBtn);

  function setState(cls, label, title) {
    btn.className = "vellum-btn" + (cls ? " " + cls : "");
    btn.textContent = label;
    if (title) btn.title = title;
  }

  function applyExists(r) {
    storyId = r && r.id ? r.id : null;
    if (!r || !r.exists) {
      setState("", "Send to Vellum", "");
    } else if (!r.has_chapter) {
      setState("add", `＋ Add this chapter (${r.chapters} saved)`, "");
    } else {
      // Settles here and stays - it only reverts if the story is deleted.
      setState("saved", `✓ In Vellum · ${r.chapters} ch`, "");
    }
  }

  async function refresh() {
    const idn = identity();
    if (!idn) return;
    const r = await bg("exists", idn);
    if (r && r.error) {
      setState("err", "Vellum: " + r.error, r.error);
      return;
    }
    applyExists(r);
  }

  /** Fetch the author avatar as bytes; background first so host perms bypass CORS. */
  function bytesToB64(buf) {
    const bytes = new Uint8Array(buf);
    let out = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      out += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(out);
  }

  function hostOf(url) {
    try {
      return new URL(url, location.href).hostname;
    } catch {
      return "";
    }
  }

  async function fetchAsB64(url, init) {
    const res = await fetch(url, init);
    if (!res.ok) throw new Error(String(res.status));
    return bytesToB64(await res.arrayBuffer());
  }

  /**
   * Re-encode an image that is already on the page, through a canvas.
   *
   * Two attempts. The first draws the live <img>, which costs no network at
   * all - but a cross-origin image taints the canvas and toDataURL throws, so
   * it only works when the picture is same-origin. The second re-requests it
   * with CORS, which works only if the host sends the headers.
   */
  function canvasB64(url) {
    const live = $$("img").find((i) => abs(i.getAttribute("src")) === url);
    const draw = (img) => {
      const cv = document.createElement("canvas");
      cv.width = img.naturalWidth || img.width || 96;
      cv.height = img.naturalHeight || img.height || 96;
      cv.getContext("2d").drawImage(img, 0, 0, cv.width, cv.height);
      return cv.toDataURL("image/png").split(",")[1] || null;
    };
    if (live && live.complete && live.naturalWidth) {
      try {
        return Promise.resolve(draw(live));
      } catch {
        /* tainted - fall through to the CORS attempt */
      }
    }
    return new Promise((resolve) => {
      const img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = () => {
        try {
          resolve(draw(img));
        } catch {
          resolve(null);
        }
      };
      img.onerror = () => resolve(null);
      img.src = url;
    });
  }

  /**
   * The author's avatar, as base64 bytes.
   *
   * Four routes, cheapest first, because FurAffinity is the awkward one. Its
   * image CDN is behind Cloudflare; this machine's DNS is fail-closed, so the
   * host only resolves through the VPN; and FurAffinity answers that VPN's exit
   * with a 403 regardless of headers. Measured, not assumed: the Vellum server
   * gets 403 from a.furaffinity.net through the proxy, direct and with a
   * browser user-agent alike. So the only thing on the network that can read
   * these bytes is the browser already displaying the picture.
   *
   *   1. bytes the background page teed off the page's own load of this
   *      picture. The only one that works on FurAffinity, and it costs no
   *      traffic, because that load already happened.
   *   2. the HTTP cache. A CORS fetch cannot reuse an image load's cache entry,
   *      so this misses on FA - but it is free, and it is the cheap hit on any
   *      site that does answer a fetch.
   *   3. the background page, which carries the extension's host permissions.
   *   4. a plain in-page fetch.
   *   5. the decoded <img>, through a canvas.
   *
   * Every route logs its outcome. The previous version failed silently, which
   * is how a send could report finding the avatar while the server received
   * nothing and quietly fell back to a hotlink.
   */
  /**
   * Bytes lifted out of an image request the browser already made.
   *
   * Nothing here fetches: the background page holds what it teed off the page's
   * own load of this picture. The common case costs no traffic at all, because
   * the avatar was already on screen before the send button was pressed. Only
   * when it was not - the extension was installed after the page loaded, say -
   * does this trigger one image load to give the filter something to read.
   */
  async function capturedB64(url) {
    const ask = async (u) => {
      const r = await bg("captured", { url: u });
      return r && r.ok ? r.b64 : null;
    };

    const already = await ask(url);
    if (already) return already;

    // An <img> load is the one request FA answers. A cache-buster guarantees it
    // actually goes to the network, so the filter has bytes to tee - a load
    // served straight from cache can go past without ever reaching one.
    const bust = url + (url.includes("?") ? "&" : "?") + "vellum=" + Date.now();
    await new Promise((resolve) => {
      const img = new Image();
      let done = false;
      const finish = () => {
        if (!done) {
          done = true;
          resolve();
        }
      };
      img.onload = finish;
      img.onerror = finish;
      setTimeout(finish, 6000);
      img.src = bust;
    });
    // onload fires when the image is decoded; the filter's onstop can land a
    // beat later.
    await new Promise((r) => setTimeout(r, 250));
    return (await ask(bust)) || (await ask(url));
  }

  async function avatarB64(url) {
    if (!url) return null;
    // Only FurAffinity is captured, and only FurAffinity needs to be. Trying
    // it elsewhere would cost a pointless image load on every AO3 and SoFurry
    // send before falling through to the fetch that was going to work anyway.
    const capturable = /(^|\.)furaffinity\.net$/i.test(hostOf(url));
    const routes = [
      ...(capturable
        ? [[
            "captured",
            async () => {
              const b = await capturedB64(url);
              if (!b) throw new Error("nothing teed off an image request");
              return b;
            },
          ]]
        : []),
      ["cache", () => fetchAsB64(url, { cache: "force-cache", credentials: "include" })],
      [
        "background",
        async () => {
          const r = await bg("fetchBinary", { url });
          if (r && r.ok) return r.b64;
          throw new Error(String((r && (r.status || r.error)) || "no response"));
        },
      ],
      ["page", () => fetchAsB64(url, { credentials: "include" })],
      [
        "canvas",
        async () => {
          const b = await canvasB64(url);
          if (!b) throw new Error("tainted or unreachable");
          return b;
        },
      ],
    ];
    const tried = [];
    for (const [name, run] of routes) {
      try {
        const b64 = await run();
        if (b64) {
          console.log(`[Vellum] avatar via ${name}: ${b64.length} b64 chars`);
          return b64;
        }
        tried.push(`${name}=empty`);
      } catch (e) {
        tried.push(`${name}=${String((e && e.message) || e).slice(0, 40)}`);
      }
    }
    console.log(`[Vellum] avatar: no route worked - ${tried.join(", ")}`);
    return null;
  }

  btn.addEventListener("click", async () => {
    if (btn.classList.contains("busy")) return;
    setState("busy", "Sending…");
    try {
      const payload = await PARSE();
      if (!payload) {
        setState("err", "Vellum: could not parse this page");
        return;
      }
      const diag = payload._diag || {};
      delete payload._diag;
      console.log(`[Vellum] ${SITE} parsed:`, JSON.stringify(diag));

      const b = await avatarB64(payload.author_avatar_url);
      if (b) payload.author_avatar_b64 = b;

      const r = await bg("save", { payload });
      if (r && r.error) {
        setState("err", "Vellum: " + r.error, r.error);
        return;
      }
      storyId = r.id;
      setState("saved", `✓ In Vellum · ${r.chapters} ch`);
    } catch (e) {
      setState("err", "Vellum: " + e.message, String(e));
    }
  });

  // What the server has an extractor for. FurAffinity accepts story
  // submissions in all of these, and its file host 403s every request this
  // extension makes for any of them - so handing over a file you downloaded
  // yourself is the only route in, whatever format the author used.
  const IMPORTABLE = ".pdf,.txt,.text,.rtf,.doc,.docx,.odt,.epub,.htm,.html,.md";

  pdfBtn.addEventListener("click", () => {
    if (!storyId) {
      setState("err", "Send to Vellum first, then Import file");
      return;
    }
    const inp = document.createElement("input");
    inp.type = "file";
    inp.accept = IMPORTABLE;
    inp.style.display = "none";
    document.body.appendChild(inp);
    inp.addEventListener("change", async () => {
      const f = inp.files && inp.files[0];
      inp.remove();
      if (!f) return;
      pdfBtn.textContent = "Importing…";
      try {
        const buf = await f.arrayBuffer();
        let s = "";
        const bytes = new Uint8Array(buf);
        for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
        // The name goes with the bytes: the server routes on magic first, but a
        // .txt has no magic to read and the extension is the only hint there is.
        const r = await bg("importFile", {
          id: storyId,
          file_b64: btoa(s),
          file_mime: f.type || "",
          file_name: f.name || "",
        });
        const failed = Boolean(r && r.error);
        pdfBtn.textContent = failed ? "Import failed" : "Imported";
        if (failed) pdfBtn.title = String(r.error);
        console.log(`[Vellum] import-file ${f.size} bytes ->`, failed ? r.error : "ok");
        refresh();
      } catch (e) {
        pdfBtn.textContent = "Import failed";
        pdfBtn.title = e.message;
        console.log("[Vellum] import-file error:", e.message);
      }
    });
    inp.click();
  });

  const visible = (el) => Boolean(el) && el.getClientRects().length > 0;

  /**
   * Put the button where it belongs for this site.
   *
   * SoFurry renders a sticky submission bar client-side and gives it TWO rows -
   * `sm:hidden` for mobile and `hidden sm:block` for desktop - of which only one
   * is ever displayed. Picking `firstElementChild` lands in the hidden one, so
   * every candidate here is checked for actually being rendered.
   *
   * Returns true once the button is sitting in the bar.
   */
  function dockSoFurry() {
    const bar =
      $("[data-submission-bar='true']") ||
      $(".sticky.bg-popover.border-t.shadow-2xl") ||
      $(".sticky.bg-popover.border-t");
    if (!bar) return false;

    // Best home: alongside the bar's own action icons, so flex makes room for
    // us instead of us covering something. The download link is the reliable
    // anchor - it is the same link the parser uses for the story body.
    const dl = bar.querySelector("a[href*='/api/submission-download/']");
    const group = dl && dl.parentElement;
    if (visible(group)) {
      wrap.classList.remove("inbar");
      wrap.classList.add("ingroup");
      if (wrap.parentElement !== group) group.insertBefore(wrap, group.firstChild);
      return true;
    }

    // Otherwise pin to the right of whichever row is actually on screen.
    const row = Array.from(bar.children).find(visible) || (visible(bar) ? bar : null);
    if (row) {
      wrap.classList.add("inbar");
      wrap.classList.remove("ingroup");
      if (getComputedStyle(row).position === "static") row.style.position = "relative";
      if (wrap.parentElement !== row) row.appendChild(wrap);
      return true;
    }
    return false;
  }

  function place() {
    if (SITE !== "sofurry") {
      if (!wrap.isConnected) {
        wrap.classList.remove("inbar", "ingroup");
        document.body.appendChild(wrap);
      }
      return;
    }
    // Already docked in a bar that is still on the page - nothing to do.
    if (wrap.isConnected && wrap.closest("[data-submission-bar='true'], .sticky.bg-popover")) return;
    if (dockSoFurry()) return;
    // Bar has not mounted yet: float, and keep trying to upgrade.
    if (!wrap.isConnected) {
      wrap.classList.remove("inbar", "ingroup");
      document.body.appendChild(wrap);
    }
  }

  let configured = false;
  let lastKey = "";

  /**
   * One tick of the whole UI. The match patterns cover each site broadly rather
   * than just its story URLs, because SoFurry routes client-side: a script
   * matched on /view/* is never injected when you arrive by clicking through
   * the site, since no page load happens. So the script loads everywhere and
   * decides here whether this is a story page.
   */
  let warned = false;
  function tick() {
    const idn = identity();
    if (!idn) {
      if (wrap.isConnected) wrap.remove();
      lastKey = "";
      // Say so once, so a URL shape I did not anticipate is reportable rather
      // than just a button that never appears.
      if (!warned && SITE === "sofurry" && $("[data-submission-bar='true']")) {
        warned = true;
        console.log(`[Vellum] submission bar found but no id in ${location.pathname} - tell me this path`);
      }
      return;
    }
    warned = false;
    place();
    if (!configured) return;
    const key = idn.url + "|" + idn.ckey;
    if (key !== lastKey) {
      lastKey = key;
      refresh();
    }
  }

  setState("", "Send to Vellum");

  bg("config").then((c) => {
    if (c && c.error) {
      place();
      return setState("err", "Vellum: " + c.error);
    }
    if (!c || !c.configured) {
      place();
      setState("err", "Vellum: set the Hyrust address and key in the companion (its toolbar icon)");
      return;
    }
    configured = true;
    tick();
  });

  tick();
  setInterval(tick, 800);
})();
