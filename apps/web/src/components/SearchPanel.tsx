import { useHiddenTag } from "../state/streamMode";
import Select from "./Select";
import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { SortField } from "../api/bindings/SortField";
import { useClient } from "../api/context";
import type { PageSort, QueryState } from "../state/pages";
import { ChevronIcon, GripIcon } from "./Icons";
import { namespaceClass } from "./tags";

const SORTS: [PageSort, string][] = [
  ["import_time", "import time"],
  ["size", "file size"],
  ["width", "width"],
  ["height", "height"],
  ["duration", "duration"],
  ["num_frames", "frames"],
  ["id", "id"],
  ["random", "random"],
];

const ORDER_LABELS: Record<SortField, [string, string]> = {
  import_time: ["newest first", "oldest first"],
  size: ["largest first", "smallest first"],
  width: ["widest first", "narrowest first"],
  height: ["tallest first", "shortest first"],
  duration: ["longest first", "shortest first"],
  num_frames: ["most frames first", "fewest frames first"],
  id: ["newest first", "oldest first"],
  random: ["random", "random"],
};

const SYSTEM_SUGGESTIONS = [
  "system:inbox",
  "system:archive",
  "system:everything",
  "system:filetype=image",
  "system:filetype=video",
  "system:filetype=animation",
  "system:has audio",
  "system:no audio",
  "system:width>=1920",
  "system:size>10mb",
  "system:duration>30s",
  "system:imported<7d",
];

const COLLAPSED_KEY = "hyrust.search.collapsed";

export default function SearchPanel({
  query,
  onChange,
  onOpenInNewPage,
  arrange,
  canArrange,
  onArrange,
}: {
  query: QueryState;
  onChange: (q: QueryState) => void;
  onOpenInNewPage: (q: Partial<QueryState>) => void;
  /** Drag and drop arranging is on. */
  arrange: boolean;
  /** Arranging moves files in import-time order, so it needs that sort. */
  canArrange: boolean;
  onArrange: (on: boolean) => void;
}) {
  const client = useClient();
  const [input, setInput] = useState("");
  const [focused, setFocused] = useState(false);
  // Where to float the suggestion list: fixed-position so no card or the
  // scrolling sidebar can clip it.
  const [anchor, setAnchor] = useState<{ left: number; top: number; width: number } | null>(null);
  const measure = () => {
    const r = inputRef.current?.getBoundingClientRect();
    if (r) setAnchor({ left: r.left, top: r.bottom + 4, width: r.width });
  };
  const [highlight, setHighlight] = useState(0);
  const [selectedTerm, setSelectedTerm] = useState<string | null>(null);
  // Folded away, the panel is one line and the tag list below gets its
  // room: on a short screen the list is otherwise a row or two. The choice
  // is kept; with none made, a short window starts folded.
  const [collapsed, setCollapsed] = useState(() => {
    const kept = localStorage.getItem(COLLAPSED_KEY);
    return kept === null ? window.innerHeight < 760 : kept === "1";
  });
  function fold(on: boolean) {
    setCollapsed(on);
    localStorage.setItem(COLLAPSED_KEY, on ? "1" : "0");
  }
  const inputRef = useRef<HTMLInputElement>(null);

  const services = useQuery({ queryKey: ["services"], queryFn: () => client.services(), staleTime: 60_000 });
  const fileDomains = services.data?.filter((s) => s.kind === "LocalFiles" || s.kind === "Trash") ?? [];
  const tagDomains = services.data?.filter((s) => s.kind === "LocalTags" || s.kind === "TagRepository") ?? [];

  // Stream mode's hidden tags are not offered while it hides.
  const hiddenTag = useHiddenTag();
  const negative = input.startsWith("-");
  const prefix = input.trim().replace(/^-/, "");
  const suggestions = useQuery({
    queryKey: ["autocomplete", prefix, query.tagDomain, "display"],
    queryFn: () => client.autocomplete(prefix, query.tagDomain, 20, true),
    enabled: prefix.length >= 1 && !prefix.startsWith("system:"),
    placeholderData: (prev) => prev,
  });
  const hits: { tag: string; count: number | null }[] = prefix.startsWith("system:")
    ? SYSTEM_SUGGESTIONS.filter((s) => s.startsWith(prefix)).map((tag) => ({ tag, count: null }))
    : prefix.length >= 1
      ? (suggestions.data ?? []).filter((h) => !hiddenTag(h.tag)).map((h) => ({ tag: h.tag, count: h.count }))
      : [];

  useEffect(() => setHighlight(0), [prefix]);

  useEffect(() => {
    if (!focused) return;
    measure();
    window.addEventListener("resize", measure);
    window.addEventListener("scroll", measure, true);
    return () => {
      window.removeEventListener("resize", measure);
      window.removeEventListener("scroll", measure, true);
    };
  }, [focused]);

  function add(term: string) {
    const t = term.trim();
    if (!t) return;
    if (!query.terms.includes(t)) onChange({ ...query, terms: [...query.terms, t] });
    setInput("");
  }

  function remove(term: string) {
    onChange({ ...query, terms: query.terms.filter((x) => x !== term) });
    if (selectedTerm === term) setSelectedTerm(null);
  }

  function onInputKey(e: React.KeyboardEvent<HTMLInputElement>) {
    if (e.key === "Enter") {
      e.preventDefault();
      if (hits.length > 0 && highlight < hits.length) add((negative ? "-" : "") + hits[highlight]!.tag);
      else add(input);
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setHighlight((h) => Math.min(h + 1, Math.max(hits.length - 1, 0)));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setHighlight((h) => Math.max(h - 1, 0));
    } else if (e.key === "Backspace" && input === "" && query.terms.length > 0) {
      remove(query.terms[query.terms.length - 1]!);
    } else if (e.key === "Escape") {
      setInput("");
      inputRef.current?.blur();
    }
  }

  function onListKey(e: React.KeyboardEvent<HTMLUListElement>) {
    if ((e.key === "Delete" || e.key === "Backspace") && selectedTerm) {
      e.preventDefault();
      remove(selectedTerm);
    }
  }

  const [desc, asc] = ORDER_LABELS[query.sort];

  // What the folded panel's input says while empty: what is being searched,
  // since the list of predicates is not on screen.
  const n = query.terms.length;
  const foldedHint =
    n === 0
      ? `search tags: ${query.scope === "all" ? "everything" : `the ${query.scope}`}`
      : `add a tag: ${n.toLocaleString()} ${n === 1 ? "predicate" : "predicates"} (backspace removes the last)`;
  // The tag input with its floating suggestions: the whole of the folded
  // panel, and the foot of the open one.
  const entry = (
    <div className="entry">
      <input
        ref={inputRef}
        value={input}
        placeholder={collapsed ? foldedHint : "type a tag, -tag, namespace:*, or system:…"}
        onChange={(e) => setInput(e.target.value)}
        onKeyDown={onInputKey}
        onFocus={() => setFocused(true)}
        onBlur={() => setTimeout(() => setFocused(false), 150)}
      />
      {focused && anchor && hits.length > 0 && (
        <ul className="suggestions floating" role="listbox" aria-label="tag suggestions" style={{ left: anchor.left, top: anchor.top, width: anchor.width }}>
          {hits.map((h, i) => (
            <li key={h.tag} role="option" aria-selected={i === highlight} className={(i === highlight ? "active " : "") + namespaceClass(h.tag)} onMouseDown={() => add((negative ? "-" : "") + h.tag)}>
              <span className={"tag" + (negative ? " neg" : "")}>
                {negative ? "-" : ""}
                {h.tag}
              </span>
              {h.count !== null && <span className="count">({h.count.toLocaleString()})</span>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );

  if (collapsed) {
    return (
      <div className="search-panel collapsed">
        {entry}
        <button className="small search-fold-btn" onClick={() => fold(false)} aria-expanded={false} aria-label="show the search and sort controls" title="show the search and sort controls">
          <ChevronIcon />
        </button>
      </div>
    );
  }

  return (
    <div className="search-panel">
      <div className="section">
        <div className="section-head">
          <span>search</span>
          <span className="section-head-actions">
            <button className="small" onClick={() => onOpenInNewPage(query)} title="open this search in a new page">
              new page
            </button>
            <button className="small search-fold-btn" onClick={() => fold(true)} aria-expanded={true} aria-label="hide the search and sort controls" title="hide the search and sort controls: more room for the tag list">
              <ChevronIcon />
            </button>
          </span>
        </div>
        <ul className="listbox predicates" role="listbox" aria-label="search terms" tabIndex={0} onKeyDown={onListKey}>
          {query.terms.map((t) => (
            <li
              key={t}
              role="option"
              aria-selected={selectedTerm === t}
              className={
                (t.startsWith("system:") ? "ns ns-system" : namespaceClass(t.replace(/^-/, ""))) +
                (t.startsWith("-") ? " negative" : "") +
                (selectedTerm === t ? " selected" : "")
              }
              onClick={() => setSelectedTerm(t)}
              onDoubleClick={() => remove(t)}
              title="double-click or Delete to remove"
            >
              <span className="tag">{t}</span>
              <button className="x" onClick={() => remove(t)} aria-label={`remove ${t}`}>
                ×
              </button>
            </li>
          ))}
          {query.terms.length === 0 && (
            <li className="muted">
              no predicates: {query.scope === "all" ? "everything" : `the ${query.scope}`} in {query.fileDomain}
            </li>
          )}
        </ul>
        {entry}
      </div>
      <div className="row sort-row">
        <label>
          sort by
          <Select
            value={query.sort}
            onChange={(e) => onChange({ ...query, sort: e.target.value as PageSort, seed: e.target.value === "random" ? Date.now() : null })}
          >
            {SORTS.map(([v, label]) => (
              <option key={v} value={v}>
                {label}
              </option>
            ))}
          </Select>
        </label>
        <button className="order" onClick={() => onChange({ ...query, descending: !query.descending })} title="toggle order">
          {query.descending ? desc : asc}
        </button>
        <button
          className={"arrange" + (arrange ? " active" : "")}
          onClick={() => onArrange(!arrange)}
          disabled={!canArrange}
          title={
            !canArrange
              ? "arranging needs the import time sort: it moves files in the library's import order"
              : arrange
                ? "arranging: drag thumbnails into order (click to stop). Moves are stored in the library, so every viewer shows the new order"
                : "arrange: drag thumbnails into order. Moves are stored in the library, so every viewer shows the new order"
          }
          aria-pressed={arrange}
        >
          <GripIcon />
          arrange
        </button>
      </div>
      <div className="row">
        <label>
          file domain
          <Select value={query.fileDomain} onChange={(e) => onChange({ ...query, fileDomain: e.target.value })}>
            {fileDomains.length === 0 && <option value={query.fileDomain}>{query.fileDomain}</option>}
            {fileDomains.map((s) => (
              <option key={s.id} value={s.name}>
                {s.name}
              </option>
            ))}
          </Select>
        </label>
        <label>
          tag domain
          <Select value={query.tagDomain ?? ""} onChange={(e) => onChange({ ...query, tagDomain: e.target.value || null })}>
            <option value="">all known tags</option>
            {tagDomains.map((s) => (
              <option key={s.id} value={s.name}>
                {s.name}
              </option>
            ))}
          </Select>
        </label>
      </div>
    </div>
  );
}
