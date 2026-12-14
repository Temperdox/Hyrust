import { Suspense, useCallback, useEffect, useRef, useState } from "react";
import { NotchedCount } from "./Notched";
import RailGroup, { MoreBelow, useScrollFades } from "./RailGroup";
import { PageBoundary, lazyPage } from "./PageBoundary";
import { useLibraryEvents } from "../api/events";
import { usePageSync } from "../state/sync";
import { useQuery } from "@tanstack/react-query";
import { useClient } from "../api/context";
import Backdrop from "./Backdrop";
import {
  loadWorkspace,
  newDownloaderPage,
  newKeysPage,
  newAccountsPage,
  newAuditPage,
  newSettingsPage,
  inboxQuery,
  newSearchPage,
  newDuplicatesPage,
  newQualityPage,
  newStatsPage,
  newSubscriptionsPage,
  newGamesPage,
  pageTitle,
  saveWorkspace,
  type Page,
  type QueryState,
  type Workspace as WorkspaceState,
} from "../state/pages";
import SearchPage from "./SearchPage";
import { PageActive } from "../state/pageActive";
import ConfirmDialog from "./ConfirmDialog";
import ContextMenu, { type MenuSection } from "./ContextMenu";
import Downloads from "./JobToasts";
import { SetupGate } from "./LibrarySetup";
import SiteSetupDialog from "./SiteSetupDialog";
import { DismissAllToasts, NotificationBell, NoticeSync, NoticeToasts } from "./Notifications";
import Tooltips from "./Tooltips";
import { toggleStreamMode, useStreamMode } from "../state/streamMode";
import { plainText } from "./RichText";
import { notify } from "../state/notifications";
import ThemeControls from "./ThemeControls";
import ServerTitle from "./ServerTitle";
import { UserCard, ViewSwitch } from "./UserCard";
import {
  BarChartIcon,
  CalendarCheckIcon,
  GamepadIcon,
  DuplicatesIcon,
  QualityIcon,
  CogIcon,
  GridIcon,
  ImportIcon,
  InboxTrayIcon,
  RoundKeyIcon,
  UsersIcon,
  AuditIcon,
  LogoMark,
  LogoutIcon,
  PlusIcon,
  RefreshIcon,
  ArchiveBoxIcon,
  TrashCanIcon,
} from "./Icons";

// Every page but the files page is its own piece of the app, fetched the
// first time it is opened: the app starts with less to read.
const DownloaderPage = lazyPage(() => import("./DownloaderPage"));
const StatsPage = lazyPage(() => import("./StatsPage"));
const QualityPage = lazyPage(() => import("./QualityPage"));
const DuplicatesPage = lazyPage(() => import("./DuplicatesPage"));
const SubscriptionsPage = lazyPage(() => import("./SubscriptionsPage"));
const GamesPage = lazyPage(() => import("./GamesPage"));
const KeysPage = lazyPage(() => import("./KeysPage"));
const AccountsPage = lazyPage(() => import("./AccountsPage"));
const AuditPage = lazyPage(() => import("./ServerLogCard"));
const SettingsPage = lazyPage(() => import("./SettingsPage"));

/// Inbox size from which the reminder shows on arrival.
const INBOX_REMINDER_AT = 100;

export default function Workspace({ onDisconnect }: { onDisconnect: () => void }) {
  const client = useClient();
  const [ws, setWs] = useState<WorkspaceState>(() => loadWorkspace());
  const [status, setStatus] = useState<string>("");
  const [totals, setTotals] = useState<Record<string, number>>({});

  useEffect(() => saveWorkspace(ws), [ws]);

  const stats = useQuery({ queryKey: ["stats"], queryFn: () => client.stats(), refetchInterval: 120_000 });
  const trashCount = stats.data?.domains.find((d) => d.service.kind === "Trash")?.files ?? 0;

  // Right-click on a rail button: what can be done to all of it at once.
  const [railMenu, setRailMenu] = useState<{ x: number; y: number; which: "trash" | "inbox" | "subscriptions" } | null>(null);
  const [railAsk, setRailAsk] = useState<"empty-trash" | "archive-all" | null>(null);
  const [railBusy, setRailBusy] = useState(false);
  const subsList = useQuery({ queryKey: ["subscriptions"], queryFn: () => client.subscriptions(), retry: false });
  const pausedTogether = useQuery({ queryKey: ["subscriptions", "paused-together"], queryFn: () => client.subscriptionsPausedTogether(), retry: false });
  const openRailMenu = (which: "trash" | "inbox" | "subscriptions") => (e: React.MouseEvent) => {
    e.preventDefault();
    // Beside the button, not under the pointer: its top level with the button's.
    const r = e.currentTarget.getBoundingClientRect();
    setRailMenu({ x: r.right + 8, y: r.top, which });
  };
  /// Every file of a search, ids only, a few thousand at a time.
  const allIds = async (scope: "all" | "inbox", fileDomain: string) => {
    const out: number[] = [];
    for (let offset = 0; ; offset += 5000) {
      const r = await client.search({ scope, terms: [], file_domain: fileDomain, tag_domain: null, sort: "id", descending: false, seed: null, ids_only: true, offset, limit: 5000 });
      out.push(...r.ids);
      if (r.ids.length < 5000) break;
    }
    return out;
  };
  const subsWord = (n: number) => `${n} ${n === 1 ? "subscription" : "subscriptions"}`;
  const railDo = async (what: () => Promise<string>, first?: () => Promise<unknown>) => {
    setRailBusy(true);
    try {
      if (first) await first();
      setStatus(await what());
    } catch (e) {
      setStatus((e as Error).message);
    } finally {
      setRailBusy(false);
      setRailAsk(null);
      void stats.refetch();
      void subsList.refetch();
      void pausedTogether.refetch();
    }
  };
  const emptyTrash = () =>
    railDo(async () => {
      const ids = await allIds("all", "trash");
      for (let i = 0; i < ids.length; i += 500) await client.purge(ids.slice(i, i + 500));
      return `emptied the trash: ${ids.length.toLocaleString()} ${ids.length === 1 ? "file" : "files"} deleted`;
    });
  const archiveAll = () =>
    railDo(async () => {
      const ids = await allIds("inbox", "my files");
      for (let i = 0; i < ids.length; i += 2000) await client.archive(ids.slice(i, i + 2000));
      return `archived ${ids.length.toLocaleString()} ${ids.length === 1 ? "file" : "files"}`;
    });
  const railSections = (which: "trash" | "inbox" | "subscriptions"): MenuSection[] => {
    if (which === "trash") return [{ title: "trash", items: [{ label: `empty the trash… (${trashCount.toLocaleString()})`, danger: true, disabled: trashCount === 0, action: () => setRailAsk("empty-trash") }] }];
    if (which === "inbox") {
      const n = stats.data?.inbox ?? 0;
      return [{ title: "inbox", items: [{ label: `archive all… (${n.toLocaleString()})`, disabled: n === 0, action: () => setRailAsk("archive-all") }] }];
    }
    const running = (subsList.data ?? []).filter((s) => !s.paused).length;
    const together = pausedTogether.data?.ids.length ?? 0;
    return [
      {
        title: "subscriptions",
        items: [
          ...(running > 0 || together === 0
            ? [{ label: `pause all (${running} running)`, disabled: running === 0, action: () => void railDo(async () => `paused ${subsWord(running)}; resume puts ${running === 1 ? "it" : "them"} back as ${running === 1 ? "it was" : "they were"}`, () => client.pauseAllSubscriptions()) }]
            : []),
          ...(together > 0
            ? [{ label: `resume as it was (${together} paused together)`, action: () => void railDo(async () => `resumed ${subsWord((await client.resumeAllSubscriptions()).resumed)}`) }]
            : []),
        ],
      },
    ];
  };

  // Pages live in the library; changes from anywhere arrive as events.
  const sync = usePageSync(client, ws, setWs);
  const live = useLibraryEvents(client, sync.onPageEvent);

  // A media element must never take the browser fullscreen (a double-click
  // on a video's controls does by default): the app's full view is the
  // viewer. Anything that slips through is backed out at once.
  useEffect(() => {
    const onChange = () => {
      const el = document.fullscreenElement;
      if (el && (el.tagName === "VIDEO" || el.tagName === "AUDIO")) void document.exitFullscreen().catch(() => {});
    };
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, []);

  const active = ws.pages.find((p) => p.id === ws.activeId) ?? ws.pages[0]!;

  const updatePage = useCallback((id: string, patch: Partial<Page>) => {
    setWs((w) => ({ ...w, pages: w.pages.map((p) => (p.id === id ? { ...p, ...patch } : p)) }));
  }, []);

  const openPage = useCallback((page: Page) => {
    setWs((w) => ({ pages: [...w.pages, page], activeId: page.id }));
  }, []);

  const closePage = useCallback((id: string) => {
    setWs((w) => {
      if (w.pages.length === 1) return w;
      const idx = w.pages.findIndex((p) => p.id === id);
      const pages = w.pages.filter((p) => p.id !== id);
      const activeId = w.activeId === id ? pages[Math.max(0, idx - 1)]!.id : w.activeId;
      return { pages, activeId };
    });
  }, []);

  const openSearch = useCallback((query: Partial<QueryState>, name?: string) => openPage(newSearchPage(name ?? "new page", query)), [openPage]);

  /// Pages in the order they were last shown, most recent first, so a rail
  /// button returns to the page of its kind the user was on last.
  const recent = useRef<string[]>([]);
  useEffect(() => {
    recent.current = [active.id, ...recent.current.filter((id) => id !== active.id)].slice(0, 64);
  }, [active.id]);

  /// Opening a job's files goes back to a page already showing them: it
  /// stays on the current page if it matches, otherwise switches to the
  /// matching page shown most recently, and creates one only when none does.
  const focusPage = useCallback((matches: (p: Page) => boolean, create: () => Page) => {
    setWs((w) => {
      const current = w.pages.find((p) => p.id === w.activeId);
      if (current && matches(current)) return w;
      const byRecency = recent.current.map((id) => w.pages.find((p) => p.id === id)).filter((p): p is Page => !!p && matches(p));
      const existing = byRecency[0] ?? w.pages.find(matches);
      if (existing) return { ...w, activeId: existing.id };
      const page = create();
      return { pages: [...w.pages, page], activeId: page.id };
    });
  }, []);

  /// Rail buttons turn the current page into the one they stand for, in its
  /// tab, rather than adding a tab or jumping to another: a page of its own
  /// comes from "new page" (or ctrl+T) followed by a rail button. A page
  /// that already is what the button stands for is left as it is.
  const switchPage = useCallback((matches: (p: Page) => boolean, create: () => Page) => {
    setWs((w) => {
      const current = w.pages.find((p) => p.id === w.activeId);
      if (current && matches(current)) return w;
      const page = create();
      if (!current) return { pages: [...w.pages, page], activeId: page.id };
      return { pages: w.pages.map((p) => (p.id === current.id ? page : p)), activeId: page.id };
    });
  }, []);
  // By scope and domain, not by name: a renamed page is still the inbox.
  const isTrash = (p: Page) => p.kind === "search" && p.query.fileDomain === "trash";
  const isInbox = (p: Page) => p.kind === "search" && p.query.scope === "inbox" && !isTrash(p);
  const isArchive = (p: Page) => p.kind === "search" && p.query.scope === "archive" && !isTrash(p);
  const isSearch = (p: Page) => p.kind === "search";
  const isFiles = (p: Page) => isSearch(p) && p.query.scope === "all" && !isTrash(p);
  /// The picture of a page's kind: the one on the rail button that opens it.
  const pageIcon = (p: Page) => {
    if (isTrash(p)) return <TrashCanIcon />;
    if (isInbox(p)) return <InboxTrayIcon />;
    if (isArchive(p)) return <ArchiveBoxIcon />;
    switch (p.kind) {
      case "search":
        return <GridIcon />;
      case "downloader":
        return <ImportIcon />;
      case "subscriptions":
        return <CalendarCheckIcon />;
      case "games":
        return <GamepadIcon />;
      case "duplicates":
        return <DuplicatesIcon />;
      case "quality":
        return <QualityIcon />;
      case "stats":
        return <BarChartIcon />;
      case "keys":
        return <RoundKeyIcon />;
      case "accounts":
        return <UsersIcon />;
      case "audit":
        return <AuditIcon />;
      case "settings":
        return <CogIcon />;
    }
  };
  /// A job's files as a page: reuse the page already showing that job.
  const openJob = useCallback(
    (q: Partial<QueryState>, name?: string) => {
      const term = q.terms?.[0];
      focusPage(
        (p) => isSearch(p) && p.query.terms.length === 1 && p.query.terms[0] === term,
        () => newSearchPage(name ?? "job", q),
      );
    },
    [focusPage],
  );

  const setTotal = useCallback((id: string, total: number) => {
    setTotals((t) => (t[id] === total ? t : { ...t, [id]: total }));
  }, []);

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA") return;
      if (e.ctrlKey && e.key.toLowerCase() === "t") {
        e.preventDefault();
        openPage(newSearchPage("new page", inboxQuery()));
      } else if (e.ctrlKey && e.key.toLowerCase() === "w") {
        e.preventDefault();
        closePage(active.id);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active.id, openPage, closePage]);

  const files = stats.data?.domains[0]?.files ?? 0;

  // the rail's list, fading at an edge with more past it
  const railScroll = useRef<HTMLDivElement>(null);
  useScrollFades(railScroll);
  const adminKinds: string[] = ["duplicates", "quality", "stats", "keys", "accounts", "audit", "settings"];

  // Once per visit: a nudge when the inbox has piled up.
  const reminded = useRef(false);
  useEffect(() => {
    if (reminded.current || !stats.data) return;
    reminded.current = true;
    const inbox = stats.data.inbox;
    if (inbox >= INBOX_REMINDER_AT) {
      notify({
        id: "inbox-reminder",
        kind: "warn",
        title: `${inbox.toLocaleString()} files are waiting in your inbox`,
        body: "Archive the ones you want to keep and trash the rest. A short inbox makes new imports easy to review.",
        ttl_ms: 15_000,
        action: { label: "open inbox", run: () => openSearch(inboxQuery(), "inbox") },
      });
    }
  }, [stats.data, openSearch]);

  return (
    <div className="app">
      {/* no browser menu anywhere on the rail: the buttons with a menu of their own open that instead */}
      <nav className="rail" aria-label="main" onContextMenu={(e) => e.preventDefault()}>
        <div className="logo" title="hyrust">
          <LogoMark />
        </div>
        {/* the pages' buttons; the admin pages' fold away into a group of
            their own after them. In a short window they scroll, fading at
            the edge where there are more. */}
        <div className="rail-scroll-wrap">
        <div className="rail-scroll" ref={railScroll}>
          <button
            className={"rail-btn" + (isFiles(active) ? " active" : "")}
            onClick={() => switchPage(isFiles, () => newSearchPage("files", { terms: [] }))}
            title="files: everything, inbox and archive"
          >
            <GridIcon />
          </button>
          <button
            className={"rail-btn" + (isInbox(active) ? " active" : "")}
            onClick={() => switchPage(isInbox, () => newSearchPage("inbox", inboxQuery()))}
            onContextMenu={openRailMenu("inbox")}
            title="inbox (right-click: archive all)"
          >
            <InboxTrayIcon />
            <NotchedCount count={stats.data && stats.data.inbox > 0 ? compact(stats.data.inbox) : null} />
          </button>
          <button
            className={"rail-btn" + (isArchive(active) ? " active" : "")}
            onClick={() => switchPage(isArchive, () => newSearchPage("archive", { ...inboxQuery(), scope: "archive" }))}
            title="archive: files you kept, out of the inbox"
          >
            <ArchiveBoxIcon />
          </button>
          <button
            className={"rail-btn" + (isTrash(active) ? " active" : "")}
            onClick={() => switchPage(isTrash, () => newSearchPage("trash", { terms: [], fileDomain: "trash" }))}
            onContextMenu={openRailMenu("trash")}
            title="trash (right-click: empty it)"
          >
            <TrashCanIcon />
            <NotchedCount count={trashCount > 0 ? compact(trashCount) : null} />
          </button>
          <button
            className={"rail-btn" + (active.kind === "downloader" ? " active" : "")}
            onClick={() => switchPage((p) => p.kind === "downloader", newDownloaderPage)}
            title="downloader: import files, urls, galleries"
          >
            <ImportIcon />
          </button>
          <button
            className={"rail-btn" + (active.kind === "subscriptions" ? " active" : "")}
            onClick={() => switchPage((p) => p.kind === "subscriptions", newSubscriptionsPage)}
            onContextMenu={openRailMenu("subscriptions")}
            title="subscriptions (right-click: pause all, resume)"
          >
            <CalendarCheckIcon />
          </button>
          <button
            className={"rail-btn" + (active.kind === "games" ? " active" : "")}
            onClick={() => switchPage((p) => p.kind === "games", newGamesPage)}
            title="Nexus: your game library"
          >
            <GamepadIcon />
          </button>
          <button className="rail-btn" onClick={() => stats.refetch()} title="refresh statistics">
            <RefreshIcon />
          </button>
          <RailGroup label="admin" lit={adminKinds.includes(active.kind)} count={null}>
            <button
              className={"rail-btn" + (active.kind === "duplicates" ? " active" : "")}
              onClick={() => switchPage((p) => p.kind === "duplicates", newDuplicatesPage)}
              title="duplicates: decide potential pairs"
            >
              <DuplicatesIcon />
            </button>
            <button
              className={"rail-btn" + (active.kind === "quality" ? " active" : "")}
              onClick={() => switchPage((p) => p.kind === "quality", newQualityPage)}
              title="low quality: small pictures, and large ones that were blown up"
            >
              <QualityIcon />
            </button>
            <button
              className={"rail-btn" + (active.kind === "stats" ? " active" : "")}
              onClick={() => switchPage((p) => p.kind === "stats", newStatsPage)}
              title="statistics"
            >
              <BarChartIcon />
            </button>
            <button
              className={"rail-btn" + (active.kind === "keys" ? " active" : "")}
              onClick={() => switchPage((p) => p.kind === "keys", newKeysPage)}
              title="agents & access keys: what AI agents and other clients may do"
            >
              <RoundKeyIcon />
            </button>
            <button
              className={"rail-btn" + (active.kind === "accounts" ? " active" : "")}
              onClick={() => switchPage((p) => p.kind === "accounts", newAccountsPage)}
              title="accounts: people, roles, sign-ups and invite codes"
            >
              <UsersIcon />
            </button>
            <button
              className={"rail-btn" + (active.kind === "audit" ? " active" : "")}
              onClick={() => switchPage((p) => p.kind === "audit", newAuditPage)}
              title="logs: what was done by whom (and undoing it), and the server's own log"
            >
              <AuditIcon />
            </button>
            <button
              className={"rail-btn" + (active.kind === "settings" ? " active" : "")}
              onClick={() => switchPage((p) => p.kind === "settings", newSettingsPage)}
              title="settings: network routes, cookies, FlareSolverr"
            >
              <CogIcon />
            </button>
          </RailGroup>
        </div>
        <MoreBelow />
        </div>
        <button className="rail-btn" onClick={onDisconnect} title="disconnect">
          <LogoutIcon />
        </button>
      </nav>
      <div className="main">
        <Backdrop />
        <header className="topbar">
          <ServerTitle live={live === "live" ? "live" : live === "offline" ? "offline" : "connecting"} />
          <div className="tabs" role="tablist">
            {ws.pages.map((p) => (
              <div
                key={p.id}
                role="tab"
                aria-selected={p.id === active.id}
                tabIndex={0}
                className={"tab" + (p.id === active.id ? " active" : "")}
                onClick={() => setWs((w) => ({ ...w, activeId: p.id }))}
                onKeyDown={(e) => {
                  if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
                  e.preventDefault();
                  setWs((w) => ({ ...w, activeId: p.id }));
                }}
                onAuxClick={(e) => {
                  if (e.button === 1) closePage(p.id);
                }}
              >
                <span className="tab-icon">{pageIcon(p)}</span>
                <span className="tab-title">{pageTitle(p)}</span>
                {(p.kind === "search" || p.kind === "quality") && totals[p.id] !== undefined && <span className="tab-count">{totals[p.id]!.toLocaleString()}</span>}
                {ws.pages.length > 1 && (
                  <button
                    className="close"
                    aria-label="close page"
                    onClick={(e) => {
                      e.stopPropagation();
                      closePage(p.id);
                    }}
                  >
                    {/* drawn, not the × character: a glyph sits where its font puts it, never dead centre */}
                    <svg viewBox="0 0 10 10" width="8" height="8" aria-hidden="true">
                      <path d="M1.5 1.5l7 7M8.5 1.5l-7 7" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" fill="none" />
                    </svg>
                  </button>
                )}
              </div>
            ))}
            {/* right after the last tab, as the desktop app has it */}
            <button className="primary new-page" onClick={() => openPage(newSearchPage("new page", inboxQuery()))} title="ctrl+T">
              <PlusIcon /> new page
            </button>
          </div>
          <span className="spacer" />
          {/* boxes as tall as the tabs: the bell, then the counts (a label and its number) */}
          <NotificationBell />
          {stats.data && (
            <div className="stat-boxes">
              <span className="stat-box">
                files <b>{files.toLocaleString()}</b>
              </span>
              <span className="stat-box">
                inbox <b>{stats.data.inbox.toLocaleString()}</b>
              </span>
            </div>
          )}
          <UserCard live={live === "live" ? "live" : live === "offline" ? "offline" : "connecting"} onSettings={() => switchPage((p) => p.kind === "settings", newSettingsPage)} />
          <ViewSwitch />
        </header>
        <div className="page-host">
          {ws.pages.map((p) => (
            <div key={p.id} className="page-slot" hidden={p.id !== active.id}>
              <PageActive.Provider value={p.id === active.id}>
              <PageBoundary>
              <Suspense fallback={<p className="muted page-loading">loading…</p>}>
              {p.kind === "search" ? (
                <SearchPage
                  page={p}
                  active={p.id === active.id}
                  onQueryChange={(query) => updatePage(p.id, { query })}
                  onPageChange={(patch) => updatePage(p.id, patch)}
                  onOpenSearch={openSearch}
                  onStatus={setStatus}
                  onTotal={(t) => setTotal(p.id, t)}
                  onLibraryChanged={() => stats.refetch()}
                />
              ) : p.kind === "quality" ? (
                <QualityPage
                  page={p}
                  active={p.id === active.id}
                  onQueryChange={(query) => updatePage(p.id, { query })}
                  onPageChange={(patch) => updatePage(p.id, patch)}
                  onOpenSearch={openSearch}
                  onStatus={setStatus}
                  onTotal={(t) => setTotal(p.id, t)}
                  onLibraryChanged={() => stats.refetch()}
                />
              ) : p.kind === "stats" ? (
                <StatsPage active={p.id === active.id} />
              ) : p.kind === "duplicates" ? (
                <DuplicatesPage active={p.id === active.id} onStatus={setStatus} />
              ) : p.kind === "games" ? (
                <GamesPage active={p.id === active.id} onStatus={setStatus} />
              ) : p.kind === "subscriptions" ? (
                <SubscriptionsPage active={p.id === active.id} onStatus={setStatus} onOpenSearch={openSearch} />
              ) : p.kind === "keys" ? (
                <KeysPage active={p.id === active.id} onStatus={setStatus} />
              ) : p.kind === "accounts" ? (
                <AccountsPage onStatus={setStatus} />
              ) : p.kind === "audit" ? (
                <AuditPage onStatus={setStatus} />
              ) : p.kind === "settings" ? (
                <SettingsPage active={p.id === active.id} onStatus={setStatus} />
              ) : (
                <DownloaderPage active={p.id === active.id} onStatus={setStatus} onLibraryChanged={() => stats.refetch()} />
              )}
              </Suspense>
              </PageBoundary>
              </PageActive.Provider>
            </div>
          ))}
        </div>
        <div className="toasts" aria-live="polite">
          <NoticeSync
            onOpenJob={(job, title) =>
              openJob(
                { terms: [`system:job=${job}`], fileDomain: "my files" },
                plainText(title).split(" subscription ")[0]?.split(" download")[0] ?? `job ${job}`,
              )
            }
          />
          <NoticeToasts />
          <Tooltips />
          <DismissAllToasts />
        </div>
        {/* not in the toast layer: that one lets clicks through to the page */}
        {railMenu && <ContextMenu x={railMenu.x} y={railMenu.y} sections={railSections(railMenu.which)} onClose={() => setRailMenu(null)} />}
        {railAsk === "empty-trash" && (
          <ConfirmDialog
            title={`delete the ${trashCount.toLocaleString()} ${trashCount === 1 ? "file" : "files"} in the trash permanently?`}
            body="Deletes the files from disk and keeps a deletion record, so the same files are not imported again by accident. This cannot be undone."
            confirmLabel="empty the trash"
            pending={railBusy}
            onConfirm={() => void emptyTrash()}
            onCancel={() => setRailAsk(null)}
          />
        )}
        {railAsk === "archive-all" && (
          <ConfirmDialog
            title={`archive all ${(stats.data?.inbox ?? 0).toLocaleString()} files in the inbox?`}
            body="Every file in the inbox is kept and moves to the archive. They can be sent back to the inbox afterwards, but not as one step."
            confirmLabel="archive all"
            focus="confirm"
            pending={railBusy}
            onConfirm={() => void archiveAll()}
            onCancel={() => setRailAsk(null)}
          />
        )}
        <SetupGate />
        <SiteSetupDialog
          onOpenSettings={() => switchPage((p) => p.kind === "settings", newSettingsPage)}
          onOpenSubscriptions={() => switchPage((p) => p.kind === "subscriptions", newSubscriptionsPage)}
        />
        <footer className="statusbar">
          {/* three columns: the downloads stay in the middle whatever the
              text on either side does */}
          <span className="statusbar-text" title={status}>
            {status}
          </span>
          <Downloads onOpenSearch={openJob} />
          <div className="statusbar-end">
            <span
              className={"live " + live}
              title={
                live === "live"
                  ? "connected to the daemon's event stream: changes show up as they happen"
                  : live === "offline"
                    ? "event stream lost; reconnecting"
                    : "connecting to the event stream"
              }
            >
              {live === "live" ? "connected to Hyrust" : live === "offline" ? "disconnected" : "connecting…"}
            </span>
            <span
              className={"sync " + (sync.state === "synced" ? "good" : sync.state === "loading" ? "busy" : "bad")}
              title={
                sync.state === "synced"
                  ? "pages and arrangements are stored in the library"
                  : sync.state === "read-only"
                    ? "this key cannot manage pages; changes stay in this browser"
                    : sync.state === "local"
                      ? "pages are kept in this browser only"
                      : "loading pages"
              }
            >
              {sync.state === "synced" ? "pages synced" : sync.state === "loading" ? "pages syncing…" : "pages not synced"}
            </span>
            <StreamPill />
            <span className="build" title="web build">
              build {__BUILD_ID__}
            </span>
            <ThemeControls />
          </div>
        </footer>
      </div>
    </div>
  );
}

/// A count short enough for a button's notch: up to 99, then "99+" (the
/// bell's, and every other count's).
function compact(n: number): string {
  return n > 99 ? "99+" : String(n);
}

/// Stream mode at a glance, and its quick toggle.
function StreamPill() {
  const mode = useStreamMode();
  return (
    <button
      className={"stream-pill" + (mode.enabled || mode.hideEnabled ? " on" : "")}
      onClick={toggleStreamMode}
      title={
        mode.enabled || mode.hideEnabled
          ? [mode.enabled && "matching pictures are blurred", mode.hideEnabled && "matching files are hidden"].filter(Boolean).join("; ") +
            ". Click to turn stream mode off (settings has the tags)"
          : "click to turn stream mode back on (settings has the tags)"
      }
    >
      {mode.enabled || mode.hideEnabled ? "stream mode active" : "stream mode"}
    </button>
  );
}
