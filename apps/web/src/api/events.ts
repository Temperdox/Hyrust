// Live updates from the daemon. `GET /events` is a server-sent event stream
// of every change the library commits; this hook turns those into React
// Query invalidations (coalesced, so a subscription importing a hundred
// files refetches a few times, not a hundred) and hands page events to the
// workspace, which owns page state.

import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { LibraryEvent } from "./bindings/LibraryEvent";
import type { Client } from "./client";

export type LiveState = "connecting" | "live" | "offline";

const KINDS = [
  "files_added",
  "files_changed",
  "files_purged",
  "page_changed",
  "page_deleted",
  "job_changed",
  "subscription_changed",
  "requests_changed",
  "reports_changed",
  "audit_changed",
  "network_changed",
  "notice",
  "notices_changed",
  "content_rules_changed",
  "accounts_changed",
  "tag_rules_changed",
  "duplicates_changed",
  "index_rebuilt",
  "games_changed",
  "nexus_tasks_changed",
];

/** Query keys (first element) a change makes stale. */
function staleKeys(ev: LibraryEvent): string[] {
  const c = ev.change;
  switch (c.kind) {
    case "files_added":
    case "files_purged":
      return ["search", "search-ids", "summaries", "stats", "activity", "count", "tags-summary", "detail"];
    case "files_changed":
      switch (c.field) {
        case "tags":
          return ["search", "search-ids", "summaries", "tags-summary", "detail", "stats"];
        case "inbox":
        case "domain":
        case "times":
          return ["search", "search-ids", "summaries", "stats", "activity", "count", "detail"];
        default:
          return ["detail"];
      }
    case "job_changed":
      return ["jobs", "job-items", "job-log"];
    case "subscription_changed":
      return ["subscriptions"];
    case "requests_changed":
      return ["sub-requests"];
    case "reports_changed":
      return ["reports", "reported-posts"];
    case "audit_changed":
      return ["audit"];
    case "notice":
    case "notices_changed":
      return ["notices"];
    case "network_changed":
      return ["network"];
    case "content_rules_changed":
      return ["content-rules", "access-keys", "search", "page-files", "detail", "tags-summary", "autocomplete"];
    case "accounts_changed":
      return ["auth-me", "users", "roles", "blocks", "invites", "access-keys", "account-settings", "identity"];
    case "tag_rules_changed":
      return ["tag-rules", "tags-summary", "autocomplete", "search", "detail", "page-files"];
    case "duplicates_changed":
      return ["duplicates", "detail"];
    case "index_rebuilt":
      return ["*"];
    case "games_changed":
      return ["games", "game", "game-tags"];
    case "nexus_tasks_changed":
      return ["nexus-tasks", "nexus-settings"];
    default:
      return [];
  }
}

const FLUSH_MS = 400;
// A long run of changes (a download, a scan) reads again this often at most.
const STEADY_MS = 1500;

export function useLibraryEvents(client: Client, onPageEvent: (ev: LibraryEvent) => void): LiveState {
  const [state, setState] = useState<LiveState>("connecting");
  const qc = useQueryClient();
  const pageHandler = useRef(onPageEvent);
  pageHandler.current = onPageEvent;

  useEffect(() => {
    const pending = new Set<string>();
    let timer: number | null = null;
    let flushed = 0;
    const flush = () => {
      timer = null;
      flushed = Date.now();
      if (pending.has("*")) {
        pending.clear();
        void qc.invalidateQueries();
        return;
      }
      for (const key of pending) void qc.invalidateQueries({ queryKey: [key] });
      pending.clear();
    };
    const schedule = (keys: string[]) => {
      for (const k of keys) pending.add(k);
      if (timer === null) timer = window.setTimeout(flush, Math.max(FLUSH_MS, flushed + STEADY_MS - Date.now()));
    };

    const es = new EventSource(client.eventsUrl());
    const onMessage = (e: MessageEvent) => {
      let ev: LibraryEvent;
      try {
        ev = JSON.parse(e.data as string) as LibraryEvent;
      } catch {
        return;
      }
      if (ev.change.kind === "page_changed" || ev.change.kind === "page_deleted") pageHandler.current(ev);
      else schedule(staleKeys(ev));
    };
    for (const k of KINDS) es.addEventListener(k, onMessage);
    es.addEventListener("hello", () => setState("live"));
    // Fell behind: refetch everything on screen.
    es.addEventListener("resync", () => schedule(["*"]));
    // The first connection comes with the page's own first fetches, so
    // there is nothing to catch up on (refetching then did every load's
    // work twice); a reconnection catches up on what changed meanwhile.
    let reconnect = false;
    es.onopen = () => {
      setState("live");
      if (reconnect) schedule(["*"]);
      reconnect = true;
    };
    es.onerror = () => setState("offline"); // EventSource reconnects by itself
    return () => {
      es.close();
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [client, qc]);

  return state;
}
