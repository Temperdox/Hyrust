import { useEffect, useMemo, useState } from "react";
import type { Client } from "./client";

/**
 * Thumbnail delivery tuned for fast scrolling.
 *
 * One `<img>` per thumbnail means one HTTP request per cell; the browser
 * queues them a few at a time, so flinging down a page shows blank cells
 * until the queue drains. Instead the grid asks this cache for the ids it is
 * about to show, the cache fetches them in packs of up to {@link PACK} in one
 * request each, keeps the compressed bytes as blob urls, and the browser only
 * decodes a thumbnail when it is actually painted. Thumbnails stay cached
 * (most recently used first) so scrolling back is instant.
 */
const PACK = 48;
const PARALLEL = 3;
const CAP = 4000;
const MAX_FAILURES = 3;

export class ThumbCache {
  private urls = new Map<number, string>();
  private queued: number[] = [];
  private queuedSet = new Set<number>();
  private pending = new Set<number>();
  private missing = new Set<number>();
  /** Failed fetches per id; after a few the id is given up as missing. */
  private failures = new Map<number, number>();
  private inflight = 0;
  private listeners = new Set<() => void>();
  private timer: number | null = null;
  /** Set when the daemon has no pack endpoint; cells then load directly. */
  direct = false;

  constructor(private readonly client: Client) {}

  /** The blob url for a thumbnail already fetched, or undefined. */
  get(id: number): string | undefined {
    const u = this.urls.get(id);
    if (u !== undefined) {
      // Re-insert so the Map's order is least recently used first.
      this.urls.delete(id);
      this.urls.set(id, u);
    }
    return u;
  }

  /** True when the daemon said this file has no thumbnail. */
  isMissing(id: number): boolean {
    return this.missing.has(id);
  }

  /** Ask for thumbnails in priority order; already known ids are skipped. */
  want(ids: number[]) {
    if (this.direct) return;
    let added = false;
    for (const id of ids) {
      if (this.urls.has(id) || this.pending.has(id) || this.queuedSet.has(id) || this.missing.has(id)) continue;
      this.queued.push(id);
      this.queuedSet.add(id);
      added = true;
    }
    if (added && this.timer === null) {
      this.timer = window.setTimeout(() => {
        this.timer = null;
        this.pump();
      }, 8);
    }
  }

  /** Drop queued requests the grid no longer needs (it scrolled elsewhere). */
  retainQueued(keep: Set<number>) {
    if (this.queued.length === 0) return;
    this.queued = this.queued.filter((id) => {
      if (keep.has(id)) return true;
      this.queuedSet.delete(id);
      return false;
    });
  }

  subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => void this.listeners.delete(fn);
  }

  private pump() {
    while (this.inflight < PARALLEL && this.queued.length > 0) {
      const batch = this.queued.splice(0, PACK);
      for (const id of batch) {
        this.queuedSet.delete(id);
        this.pending.add(id);
      }
      this.inflight++;
      void this.fetch(batch);
    }
  }

  private async fetch(batch: number[]) {
    try {
      const got = await this.client.thumbnailPack(batch);
      for (const id of batch) {
        const blob = got.get(id);
        if (blob) this.urls.set(id, URL.createObjectURL(blob));
        else this.missing.add(id);
      }
      this.evict();
    } catch (e) {
      // 404 means an older daemon without the pack route: fall back to one
      // request per cell for the rest of the session. Anything else is
      // transient: the ids go back to the front of the queue and are tried
      // again, in case one bad file sank the pack; an id that keeps failing
      // is given up as missing so its cell stops waiting.
      if ((e as { status?: number }).status === 404) {
        this.direct = true;
      } else {
        const retry: number[] = [];
        for (const id of batch) {
          const n = (this.failures.get(id) ?? 0) + 1;
          this.failures.set(id, n);
          if (n >= MAX_FAILURES) this.missing.add(id);
          else if (!this.queuedSet.has(id)) {
            retry.push(id);
            this.queuedSet.add(id);
          }
        }
        this.queued.unshift(...retry);
      }
    } finally {
      for (const id of batch) this.pending.delete(id);
      this.inflight--;
      for (const fn of this.listeners) fn();
      this.pump();
    }
  }

  private evict() {
    while (this.urls.size > CAP) {
      const oldest = this.urls.keys().next().value as number;
      const url = this.urls.get(oldest)!;
      this.urls.delete(oldest);
      URL.revokeObjectURL(url);
    }
  }
}

const caches = new WeakMap<Client, ThumbCache>();

/** One cache per client, shared by every page, re-rendering callers on arrivals. */
export function useThumbCache(client: Client): [ThumbCache, number] {
  const cache = useMemo(() => {
    let c = caches.get(client);
    if (!c) {
      c = new ThumbCache(client);
      caches.set(client, c);
    }
    return c;
  }, [client]);
  const [version, setVersion] = useState(0);
  useEffect(() => cache.subscribe(() => setVersion((v) => v + 1)), [cache]);
  return [cache, version];
}
