import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useClient } from "../api/context";
import { namespaceClass } from "./tags";

/// The Hydrus "manage tags" dialog for a selection: one tab per tag service,
/// tags with how many of the selected files carry them, add to all, remove
/// from all.
export default function ManageTagsDialog({ ids, onClose, onChanged }: { ids: number[]; onClose: () => void; onChanged: () => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const services = useQuery({ queryKey: ["services"], queryFn: () => client.services(), staleTime: 60_000 });
  const tagServices = services.data?.filter((s) => s.kind === "LocalTags" || s.kind === "TagRepository") ?? [];
  const [service, setService] = useState<string | null>(null);
  const current = service ?? tagServices[0]?.name ?? "my tags";
  const [input, setInput] = useState("");
  const [highlight, setHighlight] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  const summary = useQuery({
    queryKey: ["tags-summary", ids.join(","), current, "dialog"],
    queryFn: () => client.tagsSummary(ids, current, 2000),
    placeholderData: (prev) => prev,
  });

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
  useEffect(() => inputRef.current?.focus(), []);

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
    <div className="modal" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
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
        <ul className="listbox taglist tall">
          {(summary.data ?? []).map((t) => (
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
            <ul className="suggestions static">
              {hits.map((h, i) => (
                <li
                  key={h.tag}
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
