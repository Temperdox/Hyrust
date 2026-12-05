// Pages live in the library, not the browser: the daemon's pages API holds
// every page's query and hand-made order, so an arrangement made here shows
// up on any other device and in external viewers that read through the API.
//
// This hook keeps the workspace and the server in step. On connect it loads
// the server's pages (or, the first time, pushes the browser's). Afterwards
// every local change is written, debounced per page, and changes other
// clients make arrive as events and are applied. Writes carry a client id so
// the echo of our own change is ignored.

import { type Dispatch, type SetStateAction, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { LibraryEvent } from "../api/bindings/LibraryEvent";
import type { Client } from "../api/client";
import { type Page, type Workspace, fromPageInfo, toPageBody } from "./pages";

/**
 * "synced": pages are stored in the library and written as they change.
 * "read-only": the key cannot manage pages; the server's pages are shown
 * but changes stay in this browser. "local": the daemon has no pages API
 * (older build) or could not be reached; the browser keeps its own pages.
 */
export type SyncState = "loading" | "synced" | "read-only" | "local";

/** What the server holds for a page, as a comparable string. */
function sigs(p: Page, position: number): string {
  return JSON.stringify(toPageBody(p, position));
}

const WRITE_DELAY_MS = 350;

export function usePageSync(
  client: Client,
  ws: Workspace,
  setWs: Dispatch<SetStateAction<Workspace>>,
): { state: SyncState; clientId: string; onPageEvent: (ev: LibraryEvent) => void } {
  const clientId = useMemo(() => "web-" + Math.random().toString(36).slice(2, 10), []);
  const [state, setState] = useState<SyncState>("loading");
  const synced = useRef(new Map<string, string>());
  const canWrite = useRef(false);
  const loaded = useRef(false);
  const timers = useRef(new Map<string, number>());
  const wsRef = useRef(ws);
  wsRef.current = ws;

  // Load on connect.
  useEffect(() => {
    let cancelled = false;
    loaded.current = false;
    canWrite.current = false;
    synced.current.clear();
    setState("loading");
    (async () => {
      try {
        const me = await client.verify();
        const writable = me.permissions.includes("manage_pages");
        const list = await client.pages();
        if (cancelled) return;
        const pages = list.map(fromPageInfo).filter((p): p is Page => p !== null);
        if (pages.length > 0) {
          // A page saved before scopes is written back with its scope.
          pages.forEach((p, i) => synced.current.set(p.id, list.find((x) => x.id === p.id)?.query.scope ? sigs(p, i) : ""));
          setWs((w) => ({
            pages,
            activeId: pages.some((p) => p.id === w.activeId) ? w.activeId : pages[0]!.id,
          }));
        } else if (writable) {
          // First run against this library: the browser's pages become the
          // library's.
          const local = wsRef.current.pages;
          for (let i = 0; i < local.length; i++) {
            const p = local[i]!;
            await client.putPage(p.id, toPageBody(p, i), clientId);
            synced.current.set(p.id, sigs(p, i));
          }
          if (cancelled) return;
        }
        canWrite.current = writable;
        loaded.current = true;
        setState(writable ? "synced" : "read-only");
      } catch {
        if (!cancelled) setState("local");
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [client, clientId, setWs]);

  const queue = useCallback((id: string, work: () => Promise<unknown>) => {
    const prev = timers.current.get(id);
    if (prev !== undefined) window.clearTimeout(prev);
    timers.current.set(
      id,
      window.setTimeout(() => {
        timers.current.delete(id);
        void work().catch(() => {
          // The next change will try again; the browser keeps its copy.
        });
      }, WRITE_DELAY_MS),
    );
  }, []);

  // Write local changes.
  useEffect(() => {
    if (!loaded.current || !canWrite.current) return;
    const seen = new Set<string>();
    ws.pages.forEach((p, i) => {
      seen.add(p.id);
      const s = sigs(p, i);
      if (synced.current.get(p.id) === s) return;
      queue(p.id, () => client.putPage(p.id, toPageBody(p, i), clientId).then(() => synced.current.set(p.id, s)));
    });
    for (const id of [...synced.current.keys()]) {
      if (!seen.has(id)) {
        synced.current.delete(id);
        queue(id, () => client.deletePage(id, clientId));
      }
    }
  }, [ws.pages, client, clientId, queue]);

  // Changes made elsewhere.
  const onPageEvent = useCallback(
    (ev: LibraryEvent) => {
      if (ev.client === clientId || !loaded.current) return;
      const change = ev.change;
      if (change.kind === "page_deleted") {
        const id = change.id;
        synced.current.delete(id);
        setWs((w) => {
          const idx = w.pages.findIndex((p) => p.id === id);
          if (idx < 0 || w.pages.length === 1) return w;
          const pages = w.pages.filter((p) => p.id !== id);
          const activeId = w.activeId === id ? pages[Math.max(0, idx - 1)]!.id : w.activeId;
          return { pages, activeId };
        });
      } else if (change.kind === "page_changed") {
        const id = change.id;
        void client
          .page(id)
          .then((info) => {
            const page = fromPageInfo(info);
            if (!page) return;
            setWs((w) => {
              const pages = w.pages.some((p) => p.id === id) ? w.pages.map((p) => (p.id === id ? page : p)) : [...w.pages, page];
              // Keep tab order as the server has it, as far as we know it.
              const positions = new Map(pages.map((p, i) => [p.id, i] as const));
              positions.set(id, info.position - 0.5);
              pages.sort((a, b) => (positions.get(a.id) ?? 0) - (positions.get(b.id) ?? 0));
              pages.forEach((p, i) => {
                if (p.id === id) synced.current.set(id, sigs(page, i));
              });
              return { ...w, pages };
            });
          })
          .catch(() => {
            // Deleted again before we read it, or unreachable; events will follow.
          });
      }
    },
    [client, clientId, setWs],
  );

  return { state, clientId, onPageEvent };
}
