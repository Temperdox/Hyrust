import type { ReactNode } from "react";

// One small line icon per kind of menu action, picked from the item's
// words, so every menu in the app gets them without naming one per item.
const PATHS: Record<string, ReactNode> = {
  expand: <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />,
  tag: (
    <>
      <path d="M3 12V4h8l10 10-8 8z" />
      <circle cx="7.5" cy="8.5" r="1.3" />
    </>
  ),
  info: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 11v6M12 7.5v.5" />
    </>
  ),
  archive: (
    <>
      <rect x="3" y="4" width="18" height="5" rx="1" />
      <path d="M5 9v10a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9M10 13h4" />
    </>
  ),
  inbox: <path d="M3 13l3-8h12l3 8v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1zM3 13h5l1.5 3h5L16 13h5" />,
  copy: (
    <>
      <rect x="9" y="9" width="11" height="11" rx="2" />
      <path d="M5 15H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v1" />
    </>
  ),
  paste: (
    <>
      <rect x="5" y="4" width="14" height="17" rx="2" />
      <rect x="9" y="2" width="6" height="4" rx="1" />
      <path d="M9 12h6M9 16h4" />
    </>
  ),
  external: <path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />,
  selectAll: (
    <>
      <rect x="3" y="3" width="18" height="18" rx="3" />
      <path d="M8 12l3 3 5-6" />
    </>
  ),
  clear: (
    <>
      <rect x="3" y="3" width="18" height="18" rx="3" strokeDasharray="3 3" />
      <path d="M9 9l6 6M15 9l-6 6" />
    </>
  ),
  top: <path d="M5 4h14M12 20V9M7 13l5-5 5 5" />,
  bottom: <path d="M5 20h14M12 4v11M7 11l5 5 5-5" />,
  arrange: <path d="M12 3v18M3 12h18M12 3l-3 3M12 3l3 3M12 21l-3-3M12 21l3-3M3 12l3-3M3 12l3 3M21 12l-3-3M21 12l-3 3" />,
  trash: <path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6" />,
  erase: (
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M9 9l6 6M15 9l-6 6" />
    </>
  ),
  undo: <path d="M9 14L4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3" />,
  plus: <path d="M12 5v14M5 12h14" />,
  pause: <path d="M8 5v14M16 5v14" />,
  play: <path d="M7 4.5v15l12-7.5z" />,
  minus: <path d="M5 12h14" />,
  search: (
    <>
      <circle cx="11" cy="11" r="6.5" />
      <path d="M16 16l4.5 4.5" />
    </>
  ),
  edit: <path d="M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4" />,
  stop: (
    <>
      <path d="M6 9a6 6 0 0 1 9.5-4.9M18 9c0 5 2 6 2 6H9M4 15s2-1 2-6M10 19a2 2 0 0 0 4 0" />
      <path d="M4 4l16 16" />
    </>
  ),
  sort: <path d="M4 7h10M4 12h7M4 17h4M17 6v12M14 15l3 3 3-3" />,
  hash: <path d="M9 4L7 20M17 4l-2 16M4 9h16M3 15h16" />,
  list: <path d="M8 7h12M8 12h12M8 17h12M4 7h.01M4 12h.01M4 17h.01" />,
};

// The first rule whose words are in the label wins, so the narrow ones
// come before the broad ones ("copy tags" is a copy, not a tag).
const RULES: [RegExp, string][] = [
  [/^paste/, "paste"],
  [/^pause/, "pause"],
  [/^resume/, "play"],
  [/^empty/, "trash"],
  [/^copy/, "copy"],
  [/full view/, "expand"],
  [/new tab|open last run/, "external"],
  [/^details/, "info"],
  [/undelete|restore/, "undo"],
  [/never imported|last run's files|delete permanently/, "erase"],
  [/trash/, "trash"],
  [/back to inbox/, "inbox"],
  [/^archive/, "archive"],
  [/select all/, "selectAll"],
  [/clear selection/, "clear"],
  [/to top/, "top"],
  [/to bottom/, "bottom"],
  [/arrang/, "arrange"],
  [/^add to/, "plus"],
  [/^exclude/, "minus"],
  [/^search/, "search"],
  [/^edit/, "edit"],
  [/stop following/, "stop"],
  [/^a-z$/, "sort"],
  [/^count$/, "hash"],
  [/^default$/, "list"],
  [/tag/, "tag"],
];

export function menuIcon(label: string): ReactNode {
  const l = label.toLowerCase();
  const hit = RULES.find(([re]) => re.test(l));
  return (
    <svg className="menu-icon" viewBox="0 0 24 24" aria-hidden="true">
      {hit ? PATHS[hit[1]] : null}
    </svg>
  );
}
