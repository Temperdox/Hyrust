import { useEffect, useMemo, useRef, useState } from "react";
import { useQueries } from "@tanstack/react-query";
import type { Client } from "../api/client";
import { useClient } from "../api/context";
import { tagSpans, variants } from "../state/tagQuery";

// A textarea for stream mode's tag lists that marks, in red, every tag no
// file in the library carries (a typo such as `abld` for `abdl`). A
// textarea cannot colour single words, so a mirror of its text sits behind
// it, wrapped and scrolled the same, with the unknown tags marked; the
// textarea's own text is drawn on top as usual.

const DOMAINS = ["my files", "trash"];

/// Whether any file (in "my files" or the trash, in any tag service)
/// carries the tag, wildcards and siblings as the search reads them.
async function tagKnown(client: Client, tag: string): Promise<boolean> {
  for (const v of variants(tag)) {
    for (const domain of DOMAINS) {
      try {
        const r = await client.search({
          scope: "all",
          terms: [v],
          file_domain: domain,
          tag_domain: null,
          sort: "id",
          descending: false,
          seed: null,
          ids_only: true,
          offset: 0,
          limit: 1,
        });
        if (r.ids.length > 0) return true;
      } catch {
        // a term the search cannot read counts as unknown
      }
    }
  }
  return false;
}

function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setV(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return v;
}

export default function TagPatternBox({
  value,
  onChange,
  placeholder,
  rows = 4,
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  rows?: number;
}) {
  const client = useClient();
  const mirror = useRef<HTMLDivElement>(null);
  const spans = useMemo(() => tagSpans(value), [value]);
  // Checked a moment after typing stops, not on every key.
  const settled = useDebounced(value, 350);
  const tags = useMemo(() => [...new Set(tagSpans(settled).map((s) => s.tag.toLowerCase()))].filter((t) => t !== "*"), [settled]);
  const results = useQueries({
    // "search-ids" is refreshed whenever tags change, so a tag added to a
    // file stops being red without a reload.
    queries: tags.map((t) => ({ queryKey: ["search-ids", "tag-known", t], queryFn: () => tagKnown(client, t), staleTime: 60_000 })),
  });
  const unknown = new Set(tags.filter((_, i) => results[i]?.data === false));
  const missing = [...unknown];

  // The mirror: plain text with each unknown tag wrapped in a mark.
  const pieces: React.ReactNode[] = [];
  let at = 0;
  for (const s of spans) {
    if (!unknown.has(s.tag.toLowerCase())) continue;
    if (s.start > at) pieces.push(value.slice(at, s.start));
    pieces.push(
      <mark key={s.start} className="tag-box-unknown">
        {value.slice(s.start, s.end)}
      </mark>,
    );
    at = s.end;
  }
  pieces.push(value.slice(at));

  const sync = (e: React.UIEvent<HTMLTextAreaElement>) => {
    if (mirror.current) {
      mirror.current.scrollTop = e.currentTarget.scrollTop;
      mirror.current.scrollLeft = e.currentTarget.scrollLeft;
    }
  };

  return (
    <div className="tag-box-wrap">
      <div className="tag-box">
        <div className="tag-box-mirror" ref={mirror} aria-hidden="true">
          {pieces}
          {/* a trailing newline needs a character after it to take up a line */}
          {"​"}
        </div>
        <textarea
          className="tag-box-input"
          rows={rows}
          spellCheck={false}
          value={value}
          placeholder={placeholder}
          onChange={(e) => onChange(e.target.value)}
          onScroll={sync}
        />
      </div>
      {missing.length > 0 && (
        <div className="tag-box-note">
          no file has {missing.length === 1 ? "this tag" : "these tags"}:{" "}
          {missing.map((t, i) => (
            <span key={t}>
              {i > 0 && ", "}
              <code>{t}</code>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}
