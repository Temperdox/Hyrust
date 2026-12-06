import { useEffect, useLayoutEffect, useRef, useState } from "react";

export interface MenuItem {
  label: string;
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
  sections,
  onClose,
}: {
  x: number;
  y: number;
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

  const width = 260;
  const rows = sections.reduce((n, s) => n + s.items.length + (s.title ? 1 : 0), 0);
  const left = Math.max(8, Math.min(x, window.innerWidth - width - 8));
  // A first guess from the row count, then the real height once drawn
  // (before the browser paints), so the menu never runs off the window.
  const [height, setHeight] = useState(rows * 27 + sections.length * 10 + 16);
  useLayoutEffect(() => {
    if (ref.current) setHeight(ref.current.offsetHeight);
  }, [sections]);
  const top = Math.max(8, Math.min(y, window.innerHeight - height - 8));

  return (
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
              {item.label}
            </button>
          ))}
        </div>
      ))}
    </div>
  );
}
