import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { FileDetail } from "../api/bindings/FileDetail";
import type { NoteInfo } from "../api/bindings/NoteInfo";
import type { RatingValue } from "../api/bindings/RatingValue";
import type { ServiceInfo } from "../api/bindings/ServiceInfo";
import { useClient } from "../api/context";
import { formatSize, namespaceClass } from "./tags";

const STARS = 5;

/// One file's details with the parts that are editable here: ratings on
/// every rating service, notes, and known urls. Tags have their own dialog.
export default function FileDetailsDialog({ id, onClose }: { id: number; onClose: () => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const detail = useQuery({ queryKey: ["detail", id], queryFn: () => client.detail(id) });
  const services = useQuery({ queryKey: ["services"], queryFn: () => client.services(), staleTime: 60_000 });
  const ratingServices = (services.data ?? []).filter((s) => s.kind.startsWith("LocalRating"));
  const [error, setError] = useState<string | null>(null);
  const refresh = (d: FileDetail) => {
    qc.setQueryData(["detail", id], d);
    void qc.invalidateQueries({ queryKey: ["search"] });
    void qc.invalidateQueries({ queryKey: ["summaries"] });
  };
  const rate = useMutation({
    mutationFn: ({ service, value }: { service: string; value: RatingValue | null }) => client.setRating(id, service, value),
    onSuccess: refresh,
    onError: (e) => setError((e as Error).message),
  });
  const urls = useMutation({
    mutationFn: (body: { add?: string[]; remove?: string[] }) => client.editUrls(id, body.add ?? [], body.remove ?? []),
    onSuccess: refresh,
    onError: (e) => setError((e as Error).message),
  });
  const notes = useMutation({
    mutationFn: (list: NoteInfo[]) => client.setNotes(id, list),
    onSuccess: (d) => {
      refresh(d);
      setDraft(null);
    },
    onError: (e) => setError((e as Error).message),
  });
  const [draft, setDraft] = useState<NoteInfo[] | null>(null);
  const [newUrl, setNewUrl] = useState("");

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    }
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  const d = detail.data;
  const noteList = draft ?? d?.notes ?? [];
  const dirty = draft !== null;

  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog file-details" role="dialog" aria-label="file details">
        <div className="dialog-head">
          <strong>file {id}</strong>
          {d && (
            <span className="muted">
              {d.mime} · {formatSize(d.size)}
              {d.width && d.height ? ` · ${d.width}×${d.height}` : ""}
            </span>
          )}
          <span className="spacer" />
          <button onClick={onClose}>close (Esc)</button>
        </div>
        {!d && <p className="muted">loading…</p>}
        {d && (
          <div className="details-body">
            <section>
              <h4>hashes</h4>
              <div className="hash-rows">
                <HashRow label="sha256" value={d.sha256} />
                {d.md5 && <HashRow label="md5" value={d.md5} />}
                {d.sha1 && <HashRow label="sha1" value={d.sha1} />}
              </div>
            </section>

            <section>
              <h4>tags</h4>
              {d.tags.length === 0 && <p className="muted small-note">no tags</p>}
              {d.tags.map((svc) => (
                <div className="tag-service" key={svc.service_id}>
                  <div className="muted small-note">
                    {svc.service_name} · {svc.tags.length}
                    {svc.ai.length > 0 ? ` · ${svc.ai.length} by AI` : ""}
                  </div>
                  <div className="tag-chips">
                    {svc.tags.map((t) => (
                      <span key={t} className={"tag-chip " + namespaceClass(t)} title={svc.ai.includes(t) ? "applied by an AI agent" : undefined}>
                        <span className="tag">{t}</span>
                        {svc.ai.includes(t) && <span className="ai-badge">AI</span>}
                      </span>
                    ))}
                  </div>
                </div>
              ))}
            </section>

            <section>
              <h4>ratings</h4>
              {ratingServices.length === 0 && <p className="muted small-note">no rating services in this library</p>}
              {ratingServices.map((s) => (
                <RatingRow
                  key={s.id}
                  service={s}
                  value={d.ratings.find((r) => r.service_id === s.id)?.value ?? null}
                  pending={rate.isPending}
                  onChange={(value) => rate.mutate({ service: s.name, value })}
                />
              ))}
            </section>

            <section>
              <div className="section-row">
                <h4>notes</h4>
                <span className="spacer" />
                <button className="small" onClick={() => setDraft([...noteList, { name: `note ${noteList.length + 1}`, text: "" }])}>
                  add note
                </button>
              </div>
              {noteList.length === 0 && <p className="muted small-note">no notes</p>}
              {noteList.map((n, i) => (
                <div className="note-edit" key={i}>
                  <div className="note-head">
                    <input
                      value={n.name}
                      placeholder="name"
                      onChange={(e) => setDraft(noteList.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)))}
                    />
                    <button className="small danger" onClick={() => setDraft(noteList.filter((_, j) => j !== i))}>
                      remove
                    </button>
                  </div>
                  <textarea
                    value={n.text}
                    rows={Math.min(12, Math.max(3, n.text.split("\n").length + 1))}
                    spellCheck={false}
                    onChange={(e) => setDraft(noteList.map((x, j) => (j === i ? { ...x, text: e.target.value } : x)))}
                  />
                </div>
              ))}
              {dirty && (
                <div className="row">
                  <span className="spacer" />
                  <button className="small" onClick={() => setDraft(null)}>
                    discard
                  </button>
                  <button className="primary" disabled={notes.isPending} onClick={() => notes.mutate(noteList)}>
                    save notes
                  </button>
                </div>
              )}
            </section>

            <section>
              <h4>urls</h4>
              {d.urls.length === 0 && <p className="muted small-note">no known urls</p>}
              <ul className="url-list">
                {d.urls.map((u) => (
                  <li key={u}>
                    <a href={u} target="_blank" rel="noreferrer noopener">
                      {u}
                    </a>
                    <button className="small icon" title="forget this url" onClick={() => urls.mutate({ remove: [u] })}>
                      ×
                    </button>
                  </li>
                ))}
              </ul>
              <form
                className="row"
                onSubmit={(e) => {
                  e.preventDefault();
                  const u = newUrl.trim();
                  if (!u) return;
                  urls.mutate({ add: [u] });
                  setNewUrl("");
                }}
              >
                <input value={newUrl} onChange={(e) => setNewUrl(e.target.value)} placeholder="https://… add a url" spellCheck={false} />
                <button className="small" type="submit" disabled={!newUrl.trim() || urls.isPending}>
                  add
                </button>
              </form>
            </section>
            {error && <p className="error">{error}</p>}
          </div>
        )}
      </div>
    </div>
  );
}

function HashRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="hash-row">
      <span className="muted">{label}</span>
      <code className="mono">{value}</code>
      <button className="small" onClick={() => void navigator.clipboard.writeText(value)}>
        copy
      </button>
    </div>
  );
}

/// Like: thumbs up or down, click again to clear. Numerical: stars, click
/// the current one to clear. Counter: minus and plus.
function RatingRow({
  service,
  value,
  pending,
  onChange,
}: {
  service: ServiceInfo;
  value: RatingValue | null;
  pending: boolean;
  onChange: (v: RatingValue | null) => void;
}) {
  const like = value && "Like" in value ? value.Like : null;
  const num = value && "Numerical" in value ? value.Numerical : null;
  const count = value && "IncDec" in value ? value.IncDec : 0;
  const stars = num === null ? 0 : Math.round(num * STARS);
  return (
    <div className="rating-row">
      <span className="rating-name">{service.name}</span>
      {service.kind === "LocalRatingLike" && (
        <div className="rating-like">
          <button
            className={"small" + (like === true ? " on" : "")}
            disabled={pending}
            onClick={() => onChange(like === true ? null : { Like: true })}
            title="like"
          >
            👍 like
          </button>
          <button
            className={"small" + (like === false ? " on" : "")}
            disabled={pending}
            onClick={() => onChange(like === false ? null : { Like: false })}
            title="dislike"
          >
            👎 dislike
          </button>
        </div>
      )}
      {service.kind === "LocalRatingNumerical" && (
        <div className="rating-stars" role="radiogroup" aria-label={service.name}>
          {Array.from({ length: STARS }, (_, i) => i + 1).map((n) => (
            <button
              key={n}
              className={"star" + (n <= stars ? " on" : "")}
              disabled={pending}
              aria-label={`${n} of ${STARS}`}
              onClick={() => onChange(n === stars ? null : { Numerical: n / STARS })}
            >
              ★
            </button>
          ))}
          <span className="muted small-note">{num === null ? "not rated" : `${stars} of ${STARS}`}</span>
        </div>
      )}
      {service.kind === "LocalRatingIncDec" && (
        <div className="rating-counter">
          <button className="small" disabled={pending} onClick={() => onChange({ IncDec: count - 1 })}>
            −
          </button>
          <b>{count}</b>
          <button className="small" disabled={pending} onClick={() => onChange({ IncDec: count + 1 })}>
            +
          </button>
          {value && (
            <button className="small link" disabled={pending} onClick={() => onChange(null)}>
              clear
            </button>
          )}
        </div>
      )}
    </div>
  );
}
