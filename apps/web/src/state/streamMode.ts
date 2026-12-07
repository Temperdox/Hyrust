// Stream mode: blur pictures so the app can be shown on a stream or a
// shared screen without showing what is in them. Kept per browser (it is
// about this screen, not the library). Tags use e621's search syntax
// (tagQuery.ts): each item on a line counts on its own, `( a b )` needs
// all of a group, `~` or, `-` not, `*` wildcards. A file any line catches
// is blurred.
//
// A second list hides: a file matching it does not appear at all (no
// cell, no picture), by the same rules and with its own switch.
//
// The lists live in profiles: each has a name, a blur list and a hide
// list. Any number of profiles can be in use at once; what stream mode
// blurs and hides is everything the profiles in use list, together.

import { useMemo, useSyncExternalStore } from "react";
import { useQuery } from "@tanstack/react-query";
import { ApiError, type Client } from "../api/client";
import { evaluate, type Item, needsAll, parse, tagsOf, variants } from "./tagQuery";

export interface StreamProfile {
  id: string;
  name: string;
  blur: string[];
  hide: string[];
}

export interface StreamMode {
  enabled: boolean;
  /// Every profile, in the order they were made. Never empty.
  profiles: StreamProfile[];
  /// The ids of the profiles in use.
  active: string[];
  /// The blur lists of the profiles in use, together. Worked out from
  /// `profiles` and `active` whenever they change, never set directly.
  patterns: string[];
  /// Blur radius in pixels.
  strength: number;
  /// Files matching these are left out entirely.
  hideEnabled: boolean;
  /// The hide lists of the profiles in use, together (worked out).
  hidePatterns: string[];
  /// Which switches the status pill turns back on (what was on when it
  /// last turned everything off).
  resume: { enabled: boolean; hideEnabled: boolean };
}

const KEY = "hyrust.stream-mode";
const DEFAULT: StreamMode = {
  enabled: false,
  profiles: [{ id: "default", name: "default", blur: ["*"], hide: [] }],
  active: ["default"],
  patterns: ["*"],
  strength: 28,
  hideEnabled: false,
  hidePatterns: [],
  resume: { enabled: true, hideEnabled: false },
};

const strings = (x: unknown): string[] | null => (Array.isArray(x) ? x.filter((p): p is string => typeof p === "string") : null);

/// `patterns` and `hidePatterns` as the profiles in use make them.
function withLists(s: StreamMode): StreamMode {
  const active = s.active.filter((id) => s.profiles.some((p) => p.id === id));
  const used = s.profiles.filter((p) => active.includes(p.id));
  return { ...s, active, patterns: cleanPatterns(used.flatMap((p) => p.blur)), hidePatterns: cleanPatterns(used.flatMap((p) => p.hide)) };
}

function load(): StreamMode {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return DEFAULT;
    const v = JSON.parse(raw) as Partial<StreamMode>;
    // From before profiles: the two lists become the one profile, in use.
    const profiles: StreamProfile[] = Array.isArray(v.profiles)
      ? v.profiles
          .filter((p) => p && typeof p.id === "string" && typeof p.name === "string")
          .map((p) => ({ id: p.id, name: p.name, blur: strings(p.blur) ?? [], hide: strings(p.hide) ?? [] }))
      : [];
    const migrated = profiles.length === 0;
    if (migrated) profiles.push({ id: "default", name: "default", blur: strings(v.patterns) ?? DEFAULT.patterns, hide: strings(v.hidePatterns) ?? [] });
    return withLists({
      enabled: !!v.enabled,
      profiles,
      active: migrated ? ["default"] : (strings(v.active) ?? []),
      patterns: [],
      strength: typeof v.strength === "number" ? Math.min(60, Math.max(4, v.strength)) : DEFAULT.strength,
      hideEnabled: !!v.hideEnabled,
      hidePatterns: [],
      resume: v.resume && (v.resume.enabled || v.resume.hideEnabled) ? { enabled: !!v.resume.enabled, hideEnabled: !!v.resume.hideEnabled } : DEFAULT.resume,
    });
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

export function setStreamMode(patch: Partial<Omit<StreamMode, "patterns" | "hidePatterns">>) {
  state = withLists({ ...state, ...patch });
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

/// Whether a tag is one the hide lists name, while hiding is on: such a
/// tag is not offered as a search suggestion, so typing on a shared
/// screen does not spell out what was hidden. A tag written without a
/// namespace covers that tag under any namespace; `*` in a tag is a
/// wildcard. Tags a line only excludes (`-tag`) do not count.
export function useHiddenTag(): (tag: string) => boolean {
  const mode = useStreamMode();
  const on = mode.hideEnabled;
  const key = cleanPatterns(mode.hidePatterns).join("\n");
  return useMemo(() => {
    if (!on || key === "") return () => false;
    const named: string[] = [];
    const walk = (items: Item[]) => {
      for (const it of items) {
        if (it.op === "-") continue;
        if (it.node.kind === "tag") named.push(it.node.tag);
        else walk(it.node.items);
      }
    };
    for (const line of key.split("\n")) walk(parse(line));
    const tests = [...new Set(named.map((t) => t.toLowerCase().replace(/_/g, " ")))]
      .filter((t) => t !== "*")
      .map((t) => ({
        bare: !t.includes(":"),
        re: new RegExp("^" + t.split("*").map((part) => part.replace(/[.+?^${}()|[\]\\]/g, "\\$&")).join(".*") + "$"),
      }));
    if (tests.length === 0) return () => false;
    return (tag: string) => {
      const full = tag.toLowerCase().replace(/_/g, " ");
      const sub = full.includes(":") ? full.slice(full.indexOf(":") + 1) : full;
      return tests.some((t) => t.re.test(full) || (t.bare && t.re.test(sub)));
    };
  }, [on, key]);
}

/// A new, empty profile that is not in use yet. Returns its id.
export function addStreamProfile(): string {
  const id = Math.random().toString(36).slice(2, 10);
  const taken = new Set(state.profiles.map((p) => p.name));
  let n = state.profiles.length + 1;
  while (taken.has(`profile ${n}`)) n++;
  setStreamMode({ profiles: [...state.profiles, { id, name: `profile ${n}`, blur: [], hide: [] }] });
  return id;
}

export function saveStreamProfile(profile: StreamProfile) {
  setStreamMode({ profiles: state.profiles.map((p) => (p.id === profile.id ? profile : p)) });
}

/// The last profile cannot be deleted: there is always one to edit.
export function deleteStreamProfile(id: string) {
  if (state.profiles.length <= 1) return;
  setStreamMode({ profiles: state.profiles.filter((p) => p.id !== id), active: state.active.filter((a) => a !== id) });
}

export function setStreamProfileInUse(id: string, on: boolean) {
  setStreamMode({ active: on ? [...new Set([...state.active, id])] : state.active.filter((a) => a !== id) });
}
