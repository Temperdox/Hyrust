import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useClient } from "../api/context";
import { namespaceClass } from "./tags";

/// A text field for one tag, written as it is stored (spaces as spaces),
/// with suggestions for what is typed: the tags as stored, not as they
/// are shown, so a tag that already has a sibling can still be picked.
/// Arrows pick one, enter or tab takes it, escape puts the list away.
export default function TagInput({ value, onChange, placeholder }: { value: string; onChange: (tag: string) => void; placeholder?: string }) {
  const client = useClient();
  const ref = useRef<HTMLInputElement>(null);
  const [focused, setFocused] = useState(false);
  const [closed, setClosed] = useState(false);
  const [highlight, setHighlight] = useState(0);
  const [anchor, setAnchor] = useState<{ left: number; top: number; width: number } | null>(null);

  const prefix = value.trim().toLowerCase();
  const suggestions = useQuery({
    queryKey: ["autocomplete", prefix, null, "stored"],
    queryFn: () => client.autocomplete(prefix, null, 20, false),
    enabled: focused && prefix.length >= 1,
    placeholderData: (prev) => prev,
  });
  // Nothing to offer once the field holds exactly the one tag found.
  const found = suggestions.data ?? [];
  const hits = focused && !closed && prefix.length >= 1 && !(found.length === 1 && found[0]!.tag === prefix) ? found : [];
  useEffect(() => setHighlight(0), [prefix]);

  useEffect(() => {
    if (!focused) return;
    const measure = () => {
      const r = ref.current?.getBoundingClientRect();
      if (r) setAnchor({ left: r.left, top: r.bottom + 4, width: r.width });
    };
    measure();
    window.addEventListener("resize", measure);
    window.addEventListener("scroll", measure, true);
    return () => {
      window.removeEventListener("resize", measure);
      window.removeEventListener("scroll", measure, true);
    };
  }, [focused]);

  function take(tag: string) {
    onChange(tag);
    setClosed(true);
  }

  return (
    <>
      <input
        ref={ref}
        spellCheck={false}
        autoComplete="off"
        placeholder={placeholder}
        value={value}
        onChange={(e) => {
          setClosed(false);
          onChange(e.target.value);
        }}
        onFocus={() => {
          setFocused(true);
          setClosed(false);
        }}
        // after a click on a suggestion has had its turn
        onBlur={() => setTimeout(() => setFocused(false), 150)}
        onKeyDown={(e) => {
          if (hits.length === 0) return;
          if (e.key === "ArrowDown") {
            e.preventDefault();
            setHighlight((h) => Math.min(h + 1, hits.length - 1));
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            setHighlight((h) => Math.max(h - 1, 0));
          } else if (e.key === "Enter" || e.key === "Tab") {
            e.preventDefault();
            take(hits[Math.min(highlight, hits.length - 1)]!.tag);
          } else if (e.key === "Escape") {
            e.stopPropagation();
            setClosed(true);
          }
        }}
      />
      {anchor && hits.length > 0 && (
        <ul className="suggestions floating" style={{ left: anchor.left, top: anchor.top, width: anchor.width }}>
          {hits.map((h, i) => (
            <li
              key={h.tag}
              className={(i === highlight ? "active " : "") + namespaceClass(h.tag)}
              onMouseDown={(e) => {
                e.preventDefault();
                take(h.tag);
              }}
            >
              <span className="tag">{h.tag}</span>
              <span className="count">({h.count.toLocaleString()})</span>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
