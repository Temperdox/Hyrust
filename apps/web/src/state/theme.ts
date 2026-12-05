// Colour themes and dark/light mode. A theme sets the accent palette; the
// mode sets surfaces and text. Both are applied as attributes on <html> and
// resolved by CSS variables in styles.css.

export const THEMES = [
  { id: "sunset", name: "Sunset" },
  { id: "ocean", name: "Ocean" },
  { id: "forest", name: "Forest" },
  { id: "grape", name: "Grape" },
  { id: "ember", name: "Ember" },
  { id: "slate", name: "Slate" },
] as const;

export type ThemeId = (typeof THEMES)[number]["id"];
export type Mode = "dark" | "light";

export interface ThemeState {
  theme: ThemeId;
  mode: Mode;
}

const KEY = "hyrust.theme";
const DEFAULT: ThemeState = { theme: "sunset", mode: "dark" };

export function loadTheme(): ThemeState {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return DEFAULT;
    const parsed = JSON.parse(raw) as Partial<ThemeState>;
    const theme = THEMES.some((t) => t.id === parsed.theme) ? (parsed.theme as ThemeId) : DEFAULT.theme;
    const mode = parsed.mode === "light" || parsed.mode === "dark" ? parsed.mode : DEFAULT.mode;
    return { theme, mode };
  } catch {
    return DEFAULT;
  }
}

export function saveTheme(t: ThemeState) {
  try {
    localStorage.setItem(KEY, JSON.stringify(t));
  } catch {
    // storage unavailable; the choice just does not persist
  }
}

export function applyTheme(t: ThemeState) {
  const root = document.documentElement;
  root.dataset.theme = t.theme;
  root.dataset.mode = t.mode;
}
