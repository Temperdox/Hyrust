import { useEffect, useRef, useState } from "react";
import { applyTheme, loadTheme, saveTheme, THEMES, type ThemeId, type ThemeState } from "../state/theme";
import { ChevronIcon, MoonIcon, SunIcon } from "./Icons";

/// Theme picker and dark/light toggle for the status bar. The picker is a
/// pill that opens its own small menu above it, so it looks the same in
/// every browser.
export default function ThemeControls() {
  const [state, setState] = useState<ThemeState>(() => loadTheme());
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    applyTheme(state);
    saveTheme(state);
  }, [state]);

  useEffect(() => {
    if (!open) return;
    const close = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("mousedown", close);
      document.removeEventListener("keydown", key);
    };
  }, [open]);

  const current = THEMES.find((t) => t.id === state.theme)?.name ?? state.theme;
  const pick = (id: ThemeId) => {
    setState((s) => ({ ...s, theme: id }));
    setOpen(false);
  };

  return (
    <div className="theme-controls">
      <div className="theme-pick" ref={root} data-open={open}>
        <button aria-label={`${current} colour theme`} aria-haspopup="listbox" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
          {current}
          <span className="chev">
            <ChevronIcon />
          </span>
        </button>
        {open && (
          <ul className="theme-menu" role="listbox" aria-label="colour themes">
            {THEMES.map((t) => (
              <li key={t.id} role="option" aria-selected={t.id === state.theme}>
                <button className={t.id === state.theme ? "on" : ""} onClick={() => pick(t.id)}>
                  {t.name}
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
      <button
        className="mode-toggle"
        onClick={() => setState((s) => ({ ...s, mode: s.mode === "dark" ? "light" : "dark" }))}
        title={state.mode === "dark" ? "switch to light mode" : "switch to dark mode"}
        aria-label="toggle dark or light mode"
      >
        {state.mode === "dark" ? <SunIcon /> : <MoonIcon />}
        {state.mode === "dark" ? "light" : "dark"}
      </button>
    </div>
  );
}
