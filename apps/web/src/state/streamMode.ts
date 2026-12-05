// Stream mode: blur pictures so the app can be shown on a stream or a
// shared screen without showing what is in them. Kept per browser (it is
// about this screen, not the library). Tags use e621's search syntax
// (tagQuery.ts): each item on a line counts on its own, `( a b )` needs
// all of a group, `~` or, `-` not, `*` wildcards. A file any line catches
// is blurred.
//
// A second list hides: a file matching it does not appear at all (no
// cell, no picture), by the same rules and with its own switch.

import { useMemo, useSyncExternalStore } from "react";
import { useQuery } from "@tanstack/react-query";
import { ApiError, type Client } from "../api/client";
import { evaluate, needsAll, parse, tagsOf, variants } from "./tagQuery";

export interface StreamMode {
  enabled: boolean;
  patterns: string[];
  /// Blur radius in pixels.
  strength: number;
  /// Files matching these are left out entirely.
  hideEnabled: boolean;
  hidePatterns: string[];
  /// Which switches the status pill turns back on (what was on when it
  /// last turned everything off).
  resume: { enabled: boolean; hideEnabled: boolean };
}

const KEY = "hyrust.stream-mode";
const DEFAULT: StreamMode = {
  enabled: false,
  patterns: ["*"],
  strength: 28,
  hideEnabled: false,
  hidePatterns: [],
  resume: { enabled: true, hideEnabled: false },
};

function load(): StreamMode {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return DEFAULT;
    const v = JSON.parse(raw) as Partial<StreamMode>;
    return {
      enabled: !!v.enabled,
      patterns: Array.isArray(v.patterns) ? v.patterns.filter((p) => typeof p === "string") : DEFAULT.patterns,
      strength: typeof v.strength === "number" ? Math.min(60, Math.max(4, v.strength)) : DEFAULT.strength,
      hideEnabled: !!v.hideEnabled,
      hidePatterns: Array.isArray(v.hidePatterns) ? v.hidePatterns.filter((p) => typeof p === "string") : DEFAULT.hidePatterns,
      resume: v.resume && (v.resume.enabled || v.resume.hideEnabled) ? { enabled: !!v.resume.enabled, hideEnabled: !!v.resume.hideEnabled } : DEFAULT.resume,
    };
  } catch {
    return DEFAULT;
  }
}

let state = load();
const listeners = new Set<() => void>();

function apply() {
  document.documentElement.style.setProperty("--stream-blur", `${state.strength}px`);
  document.documentElement.classList.toggle("stream-mode", state.enabled);
}
apply();

export function setStreamMode(patch: Partial<StreamMode>) {
  state = { ...state, ...patch };
  try {
    localStorage.setItem(KEY, JSON.stringify(state));
  } catch {
    // storage unavailable: the setting lasts for this visit
  }
  apply();
  for (const l of listeners) l();
}

/// The status pill's switch: everything off if anything is on (blur and
/// hide both), otherwise back to whatever was on before.
export function toggleStreamMode() {
  if (state.enabled || state.hideEnabled) {
    setStreamMode({ enabled: false, hideEnabled: false, resume: { enabled: state.enabled, hideEnabled: state.hideEnabled } });
  } else {
    setStreamMode({ ...state.resume });
  }
}

export function useStreamMode(): StreamMode {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

/// Patterns cleaned up: whitespace collapsed, empty ones dropped, `*`
/// alone wins. Each pattern is one line, a booru-style query.
export function cleanPatterns(patterns: string[]): string[] {
  const out = [...new Set(patterns.map((p) => p.trim().toLowerCase().split(/\s+/).filter(Boolean).join(" ")).filter(Boolean))];
  return out.includes("*") ? ["*"] : out;
}

const DOMAINS = ["my files", "trash"];
const STEP = 5000;

/// Every file one search term finds, in "my files" and the trash. A term
/// the search cannot read (or a tag nobody has) finds nothing, and only
/// that term: the rest of the line still counts.
async function searchAll(client: Client, term: string): Promise<number[]> {
  const out: number[] = [];
  for (const domain of DOMAINS) {
    try {
      for (let offset = 0; ; offset += STEP) {
        const r = await client.search({
          scope: "all",
          terms: [term],
          file_domain: domain,
          tag_domain: null,
          sort: "id",
          descending: false,
          seed: null,
          ids_only: true,
          offset,
          limit: STEP,
        });
        out.push(...r.ids);
        if (r.ids.length < STEP) break;
      }
    } catch {
      // a term the search cannot read, or a domain that is not there
    }
  }
  return out;
}

/// The files a line catches (see `tagQuery.ts` for the syntax). Each tag
/// is its own search, so a misspelt or unknown tag finds nothing without
/// spoiling the rest of the line.
async function matching(client: Client, line: string): Promise<number[]> {
  const items = parse(line);
  const tags = tagsOf(items);
  const found = await Promise.all(
    tags.map(async (t) => {
      const ids = await Promise.all(variants(t).map((v) => searchAll(client, v)));
      return [t, new Set(ids.flat())] as const;
    }),
  );
  const byTag = new Map(found);
  const all = needsAll(items) ? new Set(await searchAll(client, "*")) : new Set<number>();
  return [...evaluate(items, (t) => byTag.get(t) ?? new Set(), all)];
}

/// A test for "does this file match any of these patterns", true for
/// everything until the matches are known (so nothing shows early).
function useMatcher(client: Client, on: boolean, raw: string[], kind: string): (id: number) => boolean {
  const patterns = cleanPatterns(raw);
  const all = patterns.includes("*");
  const ids = useQuery({
    // "search-ids" is refreshed whenever tags change, so a newly tagged
    // file is caught without a reload.
    queryKey: ["search-ids", "stream-mode", kind, patterns],
    queryFn: async () => {
      // One request for the whole list; a daemon from before `/files/match`
      // gets the old way, a search per tag.
      try {
        return new Set((await client.matchFiles(patterns)).ids);
      } catch (e) {
        if (!(e instanceof ApiError && (e.status === 404 || e.status === 405))) throw e;
      }
      const sets = await Promise.all(patterns.map((p) => matching(client, p)));
      return new Set(sets.flat());
    },
    enabled: on && !all && patterns.length > 0,
    staleTime: 30_000,
  });
  const set = ids.data;
  const key = patterns.join("|");
  // Stable while nothing changes, so lists filtered with it do not churn.
  return useMemo(() => {
    if (!on || key === "") return () => false;
    if (all) return () => true;
    if (!set) return () => true;
    return (id: number) => set.has(id);
  }, [on, key, all, set]);
}

/// Whether a file's picture should be blurred right now.
export function useBlurred(client: Client): (id: number) => boolean {
  const mode = useStreamMode();
  return useMatcher(client, mode.enabled, mode.patterns, "blur");
}

/// Whether a file should be left out of view entirely right now.
export function useHidden(client: Client): (id: number) => boolean {
  const mode = useStreamMode();
  return useMatcher(client, mode.hideEnabled, mode.hidePatterns, "hide");
}
