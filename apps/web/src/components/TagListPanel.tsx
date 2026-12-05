import { useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useClient } from "../api/context";
import Segmented from "./Segmented";
import { compareTags, compareTagsDefault, namespaceClass } from "./tags";

type TagSort = "default" | "count" | "name";
const ROW = 26;

export default function TagListPanel({
  ids,
  scope,
  tagDomain,
  onInclude,
  onExclude,
  onOpenInNewPage,
}: {
  ids: number[];
  scope: string;
  tagDomain: string | null;
  onInclude: (tag: string) => void;
  onExclude: (tag: string) => void;
  onOpenInNewPage: (tag: string) => void;
}) {
  const client = useClient();
  const [filter, setFilter] = useState("");
  const [sort, setSort] = useState<TagSort>("default");
  const key = useMemo(() => ids.join(","), [ids]);
  const summary = useQuery({
    queryKey: ["tags-summary", key, tagDomain, "display"],
    queryFn: () => client.tagsSummary(ids, tagDomain, 2000, true),
    enabled: ids.length > 0,
    placeholderData: (prev) => prev,
  });

  // Both orders are computed once per result set, so toggling is instant.
  const byCount = summary.data ?? [];
  const byName = useMemo(() => [...byCount].sort((a, b) => compareTags(a.tag, b.tag)), [byCount]);
  const byDefault = useMemo(() => [...byCount].sort((a, b) => compareTagsDefault(a.tag, b.tag)), [byCount]);
  const rows = useMemo(() => {
    const all = sort === "name" ? byName : sort === "default" ? byDefault : byCount;
    const f = filter.trim().toLowerCase();
    return f ? all.filter((t) => t.tag.includes(f)) : all;
  }, [byCount, byName, byDefault, sort, filter]);

  const listRef = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => listRef.current,
    estimateSize: () => ROW,
    overscan: 10,
  });

  return (
    <div className="section taglist-panel">
      <div className="section-head">
        <span className="head-title">tags · {scope}</span>
        <div className="head-tools">
          <Segmented
            label="sort tags"
            value={sort}
            onChange={setSort}
            options={[
              { value: "default", label: "default" },
              { value: "count", label: "count" },
              { value: "name", label: "a-z" },
            ]}
          />
          <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="filter" />
        </div>
      </div>
      <div className="listbox taglist" ref={listRef}>
        {rows.length > 0 && (
          <div className="virtual" style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
            {virtualizer.getVirtualItems().map((v) => {
              const t = rows[v.index]!;
              // Each row stays where it is and only its text changes (keyed
              // by slot, placed with top rather than a transform): when the
              // rows were keyed by tag and moved about, Chrome sometimes left
              // a moved row's old text painted under another until hovered.
              return (
                <div
                  key={v.index}
                  className={"item " + namespaceClass(t.tag)}
                  style={{ position: "absolute", top: v.start, left: 0, right: 0, height: ROW }}
                >
                  <button
                    className="tag"
                    onClick={() => onInclude(t.tag)}
                    onDoubleClick={() => onOpenInNewPage(t.tag)}
                    title="click: add to search · double-click: open in new page"
                  >
                    {t.tag} <span className="count">({t.count.toLocaleString()})</span>
                  </button>
                  <button className="x" onClick={() => onExclude(t.tag)} title="exclude from search">
                    −
                  </button>
                </div>
              );
            })}
          </div>
        )}
        {ids.length === 0 && <div className="item muted">nothing selected</div>}
        {ids.length > 0 && summary.isLoading && <div className="item muted">loading…</div>}
        {ids.length > 0 && !summary.isLoading && rows.length === 0 && <div className="item muted">no tags</div>}
      </div>
    </div>
  );
}
