import { useEffect, useRef } from "react";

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
  const left = Math.min(x, window.innerWidth - width - 8);
  const top = Math.min(y, Math.max(8, window.innerHeight - rows * 27 - sections.length * 10 - 16));

  return (
    <div className="context-menu" ref={ref} style={{ left, top, width }}>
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
