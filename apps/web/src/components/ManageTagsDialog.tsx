import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useClient } from "../api/context";
import { namespaceClass } from "./tags";

/// The Hydrus "manage tags" dialog for a selection: one tab per tag service,
/// tags with how many of the selected files carry them, add to all, remove
/// from all. Opened by "paste tags…" it also holds the pasted tags, to be
/// looked over and added to whichever service's tab is open.
export default function ManageTagsDialog({
  ids,
  paste = null,
  onClose,
  onChanged,
}: {
  ids: number[];
  /// Clipboard text to offer as tags; "" when the browser would not give it (the box takes a ctrl+V); null for a plain open.
  paste?: string | null;
  onClose: () => void;
  onChanged: () => void;
}) {
  const client = useClient();
  const qc = useQueryClient();
  const services = useQuery({ queryKey: ["services"], queryFn: () => client.services(), staleTime: 60_000 });
  const tagServices = services.data?.filter((s) => s.kind === "LocalTags" || s.kind === "TagRepository") ?? [];
  const [service, setService] = useState<string | null>(null);
  const current = service ?? tagServices[0]?.name ?? "my tags";
  const [input, setInput] = useState("");
  const [highlight, setHighlight] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const [pasting, setPasting] = useState(paste !== null);
  const [pasted, setPasted] = useState<string[]>(() => parseTags(paste ?? ""));

  const summary = useQuery({
    queryKey: ["tags-summary", ids.join(","), current, "dialog"],
    queryFn: () => client.tagsSummary(ids, current, 2000),
    placeholderData: (prev) => prev,
  });

  // The special tags (those with a namespace: creator, series, rating ...)
  // come first, then the general ones; each part in alphabetical order.
  const listed = useMemo(() => {
    const special = (t: string) => (t.includes(":") ? 0 : 1);
    return [...(summary.data ?? [])].sort((a, b) => special(a.tag) - special(b.tag) || a.tag.localeCompare(b.tag));
  }, [summary.data]);

  // Suggestions come from every tag service, not just the one being
  // edited: a tag the downloader knows is what you want to type here too.
  const prefix = input.trim();
  const suggestions = useQuery({
    queryKey: ["autocomplete", prefix, "all", "display"],
    queryFn: () => client.autocomplete(prefix, null, 12, true),
    enabled: prefix.length >= 1,
    placeholderData: (prev) => prev,
  });
  const hits = prefix ? (suggestions.data ?? []) : [];
  useEffect(() => setHighlight(0), [prefix]);
  useEffect(() => {
    // with nothing read from the clipboard the paste box has the cursor, for the ctrl+V
    if (paste !== "") inputRef.current?.focus();
  }, [paste]);

  const edit = useMutation({
    mutationFn: (body: { add?: string[]; remove?: string[] }) =>
      client.editTags({ ids, service: current, add: body.add ?? [], remove: body.remove ?? [], source: null }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["tags-summary"] });
      onChanged();
    },
  });

  // Enter adds the highlighted suggestion when there is one; shift-Enter
  // adds exactly what was typed.
  function submit(literal = false) {
    const pick = !literal && hits.length > 0 && highlight < hits.length ? hits[highlight]!.tag : input;
    const t = pick.trim();
    if (!t) return;
    edit.mutate({ add: [t] });
    setInput("");
  }

  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog manage-tags" role="dialog" aria-label="manage tags">
        <div className="dialog-head">
          <strong>manage tags</strong>
          <span className="muted">
            {ids.length} file{ids.length === 1 ? "" : "s"}
          </span>
          <span className="spacer" />
          <button onClick={onClose}>close (Esc)</button>
        </div>
        <div className="service-tabs">
          {tagServices.map((s) => (
            <button key={s.id} className={s.name === current ? "on" : ""} onClick={() => setService(s.name)}>
              {s.name}
            </button>
          ))}
        </div>
        {pasting && (
          <div className="paste-tags">
            <div className="paste-head">
              <strong>{pasted.length > 0 ? `${pasted.length} pasted tag${pasted.length === 1 ? "" : "s"}` : "paste tags"}</strong>
              <span className="spacer" />
              {pasted.length > 0 && (
                <button
                  className="small primary"
                  disabled={edit.isPending}
                  title="the tabs above choose which tag service they go to"
                  onClick={() =>
                    edit.mutate(
                      { add: pasted },
                      {
                        onSuccess: () => {
                          setPasted([]);
                          setPasting(false);
                        },
                      },
                    )
                  }
                >
                  add to {current}
                </button>
              )}
              <button
                className="small"
                onClick={() => {
                  setPasted([]);
                  setPasting(false);
                }}
              >
                discard
              </button>
            </div>
            {pasted.length > 0 ? (
              <ul className="paste-list">
                {pasted.map((t) => (
                  <li key={t} className={namespaceClass(t)}>
                    <span className="tag">{t}</span>
                    <button className="x" onClick={() => setPasted((p) => p.filter((x) => x !== t))} title="leave this one out">
                      ×
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <textarea
                autoFocus
                rows={3}
                placeholder="press ctrl+V here: one tag per line, or separated by commas"
                onPaste={(e) => {
                  e.preventDefault();
                  setPasted(parseTags(e.clipboardData.getData("text")));
                }}
              />
            )}
          </div>
        )}
        <ul className="listbox taglist tall">
          {listed.map((t) => (
            <li key={t.tag} className={namespaceClass(t.tag) + (t.count < ids.length ? " partial" : "")}>
              <span className="tag">{t.tag}</span>
              <span className="count" title={t.count < ids.length ? "on some of the selected files" : "on all selected files"}>
                {ids.length > 1 ? `${t.count}/${ids.length}` : ""}
              </span>
              <button className="x" onClick={() => edit.mutate({ remove: [t.tag] })} title="remove from all selected">
                ×
              </button>
            </li>
          ))}
          {summary.data && summary.data.length === 0 && <li className="muted">no tags in this service</li>}
        </ul>
        <div className="terms">
          <input
            ref={inputRef}
            value={input}
            placeholder="add tag to all selected… (Enter picks the suggestion, shift-Enter adds as typed)"
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                submit(e.shiftKey);
              } else if (e.key === "Tab" && hits.length > 0) {
                e.preventDefault();
                setInput(hits[highlight]?.tag ?? input);
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                setHighlight((h) => Math.min(h + 1, Math.max(hits.length - 1, 0)));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setHighlight((h) => Math.max(h - 1, 0));
              } else if (e.key === "Escape") {
                onClose();
              }
            }}
          />
          {hits.length > 0 && (
            <ul className="suggestions static" role="listbox" aria-label="tag suggestions">
              {hits.map((h, i) => (
                <li
                  key={h.tag}
                  role="option"
                  aria-selected={i === highlight}
                  className={i === highlight ? "active" : ""}
                  onMouseDown={() => {
                    edit.mutate({ add: [h.tag] });
                    setInput("");
                  }}
                >
                  <span>{h.tag}</span>
                  <span className="count">{h.count.toLocaleString()}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
        {edit.isError && <p className="error">{(edit.error as Error).message}</p>}
      </div>
    </div>
  );
}

/// Tags out of copied text: one per line; a single line is split at commas.
function parseTags(text: string): string[] {
  const lines = text.split(/\r?\n/).filter((l) => l.trim());
  const parts = lines.length > 1 ? lines : text.split(",");
  return [...new Set(parts.map((t) => t.trim().toLowerCase()).filter((t) => t.length > 0 && t.length <= 300))];
}
