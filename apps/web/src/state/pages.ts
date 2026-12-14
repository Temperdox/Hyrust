// Pages are the unit of work, as in the Hydrus client: each page is a search
// with its own query, results and selection. They survive a reload.

import type { InboxScope } from "../api/bindings/InboxScope";
import type { SortField } from "../api/bindings/SortField";
import type { PageBody } from "../api/bindings/PageBody";
import type { PageInfo } from "../api/bindings/PageInfo";

export type PageSort = SortField;

export interface QueryState {
  /**
   * Inbox, archive or both. It sits beside the terms, so clearing the terms
   * of an inbox page still shows the inbox.
   */
  scope: InboxScope;
  terms: string[];
  /** File service name/id; "my files" by default. */
  fileDomain: string;
  /** Tag service name/id, or null for all known tags. */
  tagDomain: string | null;
  sort: PageSort;
  descending: boolean;
  seed: number | null;
}

export type PageKind = "search" | "downloader" | "stats" | "subscriptions" | "keys" | "accounts" | "audit" | "settings" | "duplicates" | "quality" | "games";

export interface Page {
  id: string;
  kind: PageKind;
  name: string;
  query: QueryState;
  /**
   * Drag and drop arranging is switched on. Arranging moves files in the
   * library's import-time order (the daemon edits their import times), so
   * it is a mode of this page, not an order of its own.
   */
  arrange?: boolean;
}

export interface Workspace {
  pages: Page[];
  activeId: string;
}

export function defaultQuery(): QueryState {
  return {
    scope: "all",
    terms: [],
    fileDomain: "my files",
    tagDomain: null,
    sort: "import_time",
    descending: true,
    seed: null,
  };
}

let counter = 0;
export function newId(): string {
  counter += 1;
  return `${Date.now().toString(36)}-${counter}`;
}

/** The query a new page starts with: the inbox, as in Hydrus. */
export function inboxQuery(): Partial<QueryState> {
  return { scope: "inbox", terms: [], fileDomain: "my files" };
}

/**
 * Pages saved before scopes held the inbox as a system:inbox term, which
 * clearing the terms took away. Such a page (scope missing) gets its scope
 * from that term, or, when the term is gone, from its name, so a page
 * still called inbox or archive is one again.
 */
export function liftScope(kind: string, name: string, query: Omit<QueryState, "scope"> & { scope?: InboxScope | null }): QueryState {
  if (query.scope) return query as QueryState;
  const has = (t: string) => query.terms.includes(t);
  const scope: InboxScope =
    kind !== "search"
      ? "all"
      : has("system:inbox")
        ? "inbox"
        : has("system:archive")
          ? "archive"
          : name === "inbox" || name === "archive"
            ? name
            : "all";
  const terms = scope === "all" ? query.terms : query.terms.filter((t) => t !== "system:inbox" && t !== "system:archive");
  return { ...query, scope, terms };
}

export function newSearchPage(name = "new page", query: Partial<QueryState> = {}): Page {
  return { id: newId(), kind: "search", name, query: { ...defaultQuery(), ...query } };
}

export function newDownloaderPage(): Page {
  return { id: newId(), kind: "downloader", name: "downloader", query: defaultQuery() };
}

/** Nexus, the game library. */
export function newGamesPage(): Page {
  return { id: newId(), kind: "games", name: "games", query: defaultQuery() };
}

export function newSubscriptionsPage(): Page {
  return { id: newId(), kind: "subscriptions", name: "subscriptions", query: defaultQuery() };
}

export function newQualityPage(): Page {
  return { id: newId(), kind: "quality", name: "low quality", query: { ...defaultQuery(), scope: "all", terms: ["system:detail<600"] } };
}

export function newDuplicatesPage(): Page {
  return { id: newId(), kind: "duplicates", name: "duplicates", query: defaultQuery() };
}

export function newStatsPage(): Page {
  return { id: newId(), kind: "stats", name: "stats", query: defaultQuery() };
}

export function newKeysPage(): Page {
  return { id: newId(), kind: "keys", name: "agents & keys", query: defaultQuery() };
}

export function newAccountsPage(): Page {
  return { id: newId(), kind: "accounts", name: "accounts", query: defaultQuery() };
}

export function newAuditPage(): Page {
  return { id: newId(), kind: "audit", name: "audit log", query: defaultQuery() };
}

export function newSettingsPage(): Page {
  return { id: newId(), kind: "settings", name: "settings", query: defaultQuery() };
}

export function pageTitle(p: Page): string {
  if (p.kind === "downloader") return "downloader";
  if (p.kind === "games") return "games";
  if (p.kind === "keys") return "agents & keys";
  if (p.kind === "accounts") return "accounts";
  if (p.kind === "audit") return "audit log";
  if (p.kind === "settings") return "settings";
  if (p.kind === "stats") return "stats";
  if (p.kind === "duplicates") return "duplicates";
  if (p.kind === "quality") return "low quality";
  if (p.kind === "subscriptions") return "subscriptions";
  if (p.name !== "new page") return p.name;
  const t = p.query.terms.filter((x) => !x.startsWith("system:"));
  return t.length ? t.slice(0, 2).join(" ") : p.query.scope === "all" ? "files" : p.query.scope;
}

const KEY = "hyrust.workspace";

/**
 * Pages live in localStorage so a closed browser comes back to the same
 * pages, like a Hydrus session; older builds used sessionStorage, which is
 * read once as a fallback.
 */
export function loadWorkspace(): Workspace {
  try {
    const raw = localStorage.getItem(KEY) ?? sessionStorage.getItem(KEY);
    if (raw) {
      const ws = JSON.parse(raw) as Workspace;
      // Older sessions had an "import" page kind.
      for (const p of ws.pages as { kind: string; name: string; query?: { sort?: string }; order?: unknown }[]) {
        if (p.kind === "import") {
          p.kind = "downloader";
          p.name = "downloader";
        }
        // Earlier builds had a page-local "manual" sort; arranging now
        // edits import times instead.
        if (p.query && p.query.sort === "manual") p.query.sort = "import_time";
        if (p.query) p.query = liftScope(p.kind, p.name, p.query as QueryState);
        delete p.order;
      }
      if (ws.pages.length > 0) return ws;
    }
  } catch {
    // fall through
  }
  const first = newSearchPage("inbox", inboxQuery());
  return { pages: [first], activeId: first.id };
}

export function saveWorkspace(ws: Workspace) {
  try {
    localStorage.setItem(KEY, JSON.stringify(ws));
  } catch {
    // ignore
  }
}

const KINDS: PageKind[] = ["search", "downloader", "stats", "subscriptions", "keys", "accounts", "audit", "settings", "duplicates", "quality", "games"];
const SORTS: SortField[] = ["import_time", "size", "width", "height", "duration", "num_frames", "id", "random"];

/** The wire form of a page for the library's pages API. */
export function toPageBody(p: Page, position: number): PageBody {
  return {
    position,
    kind: p.kind,
    name: p.name,
    query: {
      scope: p.query.scope,
      terms: p.query.terms,
      file_domain: p.query.fileDomain,
      tag_domain: p.query.tagDomain,
      sort: p.query.sort,
      descending: p.query.descending,
      seed: p.query.seed,
    },
  };
}

/** A page as the library stores it; null for a kind this build lacks. */
export function fromPageInfo(info: PageInfo): Page | null {
  if (!KINDS.includes(info.kind as PageKind)) return null;
  const q = info.query;
  return {
    id: info.id,
    kind: info.kind as PageKind,
    name: info.name,
    query: liftScope(info.kind, info.name, {
      scope: q.scope,
      terms: q.terms,
      fileDomain: q.file_domain ?? "my files",
      tagDomain: q.tag_domain,
      sort: SORTS.includes(q.sort as SortField) ? (q.sort as SortField) : "import_time",
      descending: q.descending,
      seed: q.seed,
    }),
  };
}
