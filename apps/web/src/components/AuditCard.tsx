import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useClient } from "../api/context";

/// The audit log: what was done to reports, accounts and requests, by
/// whom, newest first. A line that can be put back has an undo.
export default function AuditCard({ onStatus, full }: { onStatus: (s: string) => void; full?: boolean }) {
  const client = useClient();
  const qc = useQueryClient();
  // Not everyone may read it: a refusal just means the card stays away.
  const log = useQuery({ queryKey: ["audit"], queryFn: () => client.audit(), retry: false });
  const [error, setError] = useState<string | null>(null);
  const [more, setAll] = useState(false);
  const all = more || !!full;
  const undo = useMutation({
    mutationFn: (id: number) => client.undoAudit(id),
    onSuccess: () => {
      setError(null);
      onStatus("undone");
      for (const k of ["audit", "reports", "reported-posts", "users"]) void qc.invalidateQueries({ queryKey: [k] });
    },
    onError: (e) => setError((e as Error).message),
  });
  if (!log.data)
    return full ? (
      <section className="card keys-list audit-card">
        <div className="section-head">
          <h3>audit log</h3>
        </div>
        <p className="muted keys-empty">{log.isLoading ? "loading" : "the audit log is for admins, the owner and those who review reported posts"}</p>
      </section>
    ) : null;
  const shown = all ? log.data : log.data.slice(0, 12);
  return (
    <section className="card keys-list audit-card">
      <div className="section-head">
        <h3>audit log</h3>
        <span className="muted">{log.data.length}</span>
      </div>
      {log.data.length === 0 && <p className="muted keys-empty">nothing has been logged yet</p>}
      <ul className="audit-rows">
        {shown.map((l) => (
          <li key={l.id} className={l.undone_ms ? "undone" : ""}>
            <span className={"audit-kind " + l.kind}>{l.kind}</span>
            <span className="audit-what">
              <b>{l.actor}</b> {l.summary}
              {l.undone_ms && <span className="muted small-note"> (undone by {l.undone_by ?? "someone"})</span>}
            </span>
            <span className="muted small-note audit-when">{new Date(Number(l.at_ms)).toLocaleString()}</span>
            {l.can_undo ? (
              <button className="small" disabled={undo.isPending} onClick={() => undo.mutate(Number(l.id))}>
                undo
              </button>
            ) : (
              <span />
            )}
          </li>
        ))}
      </ul>
      {error && <p className="error">{error}</p>}
      {!full && log.data.length > 12 && (
        <button className="small audit-more" onClick={() => setAll(!all)}>
          {all ? "show the newest only" : `show all ${log.data.length}`}
        </button>
      )}
    </section>
  );
}
