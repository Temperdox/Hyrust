import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { menuIcon } from "./menuIcons";
import { createPortal } from "react-dom";

export interface MenuItem {
  label: string;
  /// Drawn before the label; without one, an icon is picked from the label's words.
  icon?: ReactNode;
  action?: () => void;
  disabled?: boolean;
  danger?: boolean;
}

export interface MenuSection {
  title?: string;
  items: MenuItem[];
}

export default function ContextMenu({
  x,
  y,
  above,
  sections,
  onClose,
}: {
  x: number;
  y: number;
  /// The top of the button the menu hangs from: where the menu does not
  /// fit below, it opens upwards from here instead.
  above?: number;
  sections: MenuSection[];
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    function onDown(e: MouseEvent) {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    }
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") onClose();
    }
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [onClose]);

  const width = 290;
  const rows = sections.reduce((n, s) => n + s.items.length + (s.title ? 1 : 0), 0);
  const left = Math.max(8, Math.min(x, window.innerWidth - width - 8));
  // A first guess from the row count, then the real height once drawn
  // (before the browser paints), so the menu never runs off the window.
  const [height, setHeight] = useState(rows * 27 + sections.length * 10 + 16);
  useLayoutEffect(() => {
    if (ref.current) setHeight(ref.current.offsetHeight);
  }, [sections]);
  const fits = y + height <= window.innerHeight - 8;
  const top = !fits && above !== undefined && above - height - 4 >= 8 ? above - height - 4 : Math.max(8, Math.min(y, window.innerHeight - height - 8));

  // Drawn on the page itself, not inside whatever opened it: a list that
  // fades at its edges, or scrolls, would fade or cut the menu with it.
  return createPortal(
    <div className="context-menu" ref={ref} style={{ left, top, width, maxHeight: "calc(100vh - 16px)", overflowY: "auto" }}>
      {sections.map((s, i) => (
        <div className="menu-section" key={i}>
          {s.title && <div className="menu-title">{s.title}</div>}
          {s.items.map((item, j) => (
            <button
              key={j}
              disabled={item.disabled}
              className={item.danger ? "danger" : ""}
              onClick={() => {
                item.action?.();
                onClose();
              }}
            >
              {item.icon ?? menuIcon(item.label)}
              <span>{item.label}</span>
            </button>
          ))}
        </div>
      ))}
    </div>,
    document.body,
  );
}
