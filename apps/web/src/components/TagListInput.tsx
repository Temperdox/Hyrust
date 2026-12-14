import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useClient } from "../api/context";
import { namespaceClass } from "./tags";

/// A tag as it is typed here: one word, underscores for its spaces.
const word = (tag: string) => tag.trim().replace(/\s+/g, "_");
const show = (tags: string[]) => tags.map(word).join(" ");
/// The words of the field as tags (spaces back for underscores), each once.
const parse = (text: string) =>
  text
    .split(/\s+/)
    .map((w) => w.replace(/_/g, " ").trim().toLowerCase())
    .filter((t, i, a) => t.length > 0 && a.indexOf(t) === i);

/// A text field for a list of tags, separated by spaces as in a booru
/// search (a tag's own spaces are typed as underscores), with the same
/// suggestions the search box gives for the word being typed. Arrows
/// pick one, enter or tab takes it, escape puts the list away.
///
/// `stored` suggests tags as they are stored rather than as they are shown,
/// so one that already has a sibling can still be picked.
export default function TagListInput({
  value,
  onChange,
  placeholder,
  stored,
  games,
}: {
  value: string[];
  onChange: (tags: string[]) => void;
  placeholder?: string;
  stored?: boolean;
  /** Suggest the tags on Nexus's games instead of the files'. */
  games?: boolean;
}) {
  const client = useClient();
  const ref = useRef<HTMLInputElement>(null);
  const [text, setText] = useState(() => show(value));
  const [caret, setCaret] = useState(0);
  const [focused, setFocused] = useState(false);
  const [closed, setClosed] = useState(false);
  const [highlight, setHighlight] = useState(0);
  const [anchor, setAnchor] = useState<{ left: number; top: number; width: number } | null>(null);

  // Keep what was typed unless the list changed from outside.
  const key = value.join("\n");
  useEffect(() => {
    setText((t) => (parse(t).join("\n") === key ? t : show(value)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  // The word the caret is in.
  const start = text.slice(0, caret).search(/\S*$/);
  const end = caret + (text.slice(caret).match(/^\S*/)?.[0].length ?? 0);
  const prefix = text.slice(start, caret).replace(/_/g, " ").toLowerCase();
  const suggestions = useQuery({
    queryKey: ["autocomplete", prefix, null, games ? "games" : stored ? "stored" : "display"],
    queryFn: () => (games ? client.gameTags(prefix, 20) : client.autocomplete(prefix, null, 20, !stored)),
    enabled: focused && prefix.length >= 1,
    placeholderData: (prev) => prev,
  });
  const hits = focused && !closed && prefix.length >= 1 ? (suggestions.data ?? []) : [];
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

  function change(next: string, at: number) {
    setText(next);
    setCaret(at);
    setClosed(false);
    onChange(parse(next));
  }

  function take(tag: string) {
    const next = text.slice(0, start) + word(tag) + " " + text.slice(end).replace(/^\s+/, "");
    const at = start + word(tag).length + 1;
    change(next, at);
    requestAnimationFrame(() => {
      ref.current?.focus();
      ref.current?.setSelectionRange(at, at);
    });
  }

  return (
    <>
      <input
        ref={ref}
        spellCheck={false}
        autoComplete="off"
        placeholder={placeholder}
        value={text}
        onChange={(e) => change(e.target.value, e.target.selectionStart ?? e.target.value.length)}
        onSelect={(e) => setCaret(e.currentTarget.selectionStart ?? 0)}
        onFocus={() => setFocused(true)}
        onBlur={() => {
          // after a click on a suggestion has had its turn
          setTimeout(() => setFocused(false), 150);
          setText((t) => show(parse(t)));
        }}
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
        <ul className="suggestions floating" role="listbox" aria-label="tag suggestions" style={{ left: anchor.left, top: anchor.top, width: anchor.width }}>
          {hits.map((h, i) => (
            <li
              key={h.tag}
              role="option"
              aria-selected={i === highlight}
              className={(i === highlight ? "active " : "") + namespaceClass(h.tag)}
              onMouseDown={(e) => {
                e.preventDefault();
                take(h.tag);
              }}
            >
              <span className="tag">{word(h.tag)}</span>
              <span className="count">({h.count.toLocaleString()})</span>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
