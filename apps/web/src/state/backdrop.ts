// The app's background as a slow show of pictures from the archive.
// Opt in, and kept per browser like stream mode: it is about this screen,
// not the library.

import { useSyncExternalStore } from "react";

export type BackdropUnit = "seconds" | "minutes" | "hours";

export interface BackdropSettings {
  enabled: boolean;
  /// How long each picture stays, in `unit`s.
  every: number;
  unit: BackdropUnit;
  /// How strongly the pictures show, 0 to 100: 0 is only the theme's
  /// ground colour, 100 the picture as it is. The rest is a veil of the
  /// ground colour over it, so lower is darker in a dark theme and paler
  /// in a light one.
  strength: number;
}

const KEY = "hyrust.backdrop";
const DEFAULT: BackdropSettings = { enabled: false, every: 5, unit: "minutes", strength: 38 };
const UNIT_MS: Record<BackdropUnit, number> = { seconds: 1000, minutes: 60_000, hours: 3_600_000 };
/// Never faster than this: each change downloads a whole picture.
export const MIN_INTERVAL_MS = 5000;

function load(): BackdropSettings {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "null") as Partial<BackdropSettings> | null;
    if (!v) return DEFAULT;
    return {
      enabled: !!v.enabled,
      every: typeof v.every === "number" && v.every > 0 ? v.every : DEFAULT.every,
      unit: v.unit === "seconds" || v.unit === "minutes" || v.unit === "hours" ? v.unit : DEFAULT.unit,
      strength: typeof v.strength === "number" && v.strength >= 0 && v.strength <= 100 ? v.strength : DEFAULT.strength,
    };
  } catch {
    return DEFAULT;
  }
}

let state = load();
const listeners = new Set<() => void>();

export function setBackdrop(patch: Partial<BackdropSettings>) {
  state = { ...state, ...patch };
  try {
    localStorage.setItem(KEY, JSON.stringify(state));
  } catch {
    // storage unavailable: the setting lasts for this visit
  }
  for (const l of listeners) l();
}

export function useBackdrop(): BackdropSettings {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

export function intervalMs(s: BackdropSettings): number {
  return Math.max(MIN_INTERVAL_MS, Math.round(s.every * UNIT_MS[s.unit]));
}
