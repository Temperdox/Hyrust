import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { SubRequestInfo } from "../api/bindings/SubRequestInfo";
import type { SubscriptionInfo } from "../api/bindings/SubscriptionInfo";
import { useClient } from "../api/context";
import Select from "./Select";
import { toBody } from "./SubscriptionsPage";

/// Requests people made on the booru for the library to subscribe to
/// something. Whoever the account settings let decide sees them here:
/// accept (optionally adding the query to one of the subscriptions in the
/// same step) or deny, with a word back to the person either way.
export default function RequestsCard({ onStatus }: { onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  // Not everyone may see these: a refusal just means the card stays away.
  const requests = useQuery({ queryKey: ["sub-requests"], queryFn: () => client.subRequests(true), retry: false });
  const subs = useQuery({ queryKey: ["subscriptions"], queryFn: () => client.subscriptions(), retry: false });
  const [error, setError] = useState<string | null>(null);
  const act = useMutation({
    mutationFn: (f: () => Promise<unknown>) => f(),
    onSuccess: () => {
      setError(null);
      void qc.invalidateQueries({ queryKey: ["sub-requests"] });
      void qc.invalidateQueries({ queryKey: ["subscriptions"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  if (!requests.data) return null;
  const waiting = requests.data.filter((r) => r.status === "pending");
  const decided = requests.data.filter((r) => r.status !== "pending");

  const decide = (r: SubRequestInfo, accept: boolean, reply: string, into: SubscriptionInfo | null) =>
    act.mutate(
      async () => {
        if (accept && into && !into.queries.some((q) => q.text.toLowerCase() === r.query.toLowerCase())) {
          const body = toBody(into);
          await client.updateSubscription(into.id, { ...body, queries: [...body.queries, { text: r.query, name: "", tags: [], paused: false }] });
        }
        await client.decideRequest(r.id, { accept, reply, subscription: accept && into ? into.id : null });
      },
      { onSuccess: () => onStatus(accept ? `accepted ${r.user_name}'s request${into ? ` and added it to ${into.name}` : ""}` : `denied ${r.user_name}'s request`) },
    );

  return (
    <section className={"card keys-list requests-card" + (waiting.length > 0 ? " attention" : "")}>
      <div className="section-head">
        <h3>subscription requests</h3>
        <span className="muted">{waiting.length}</span>
      </div>
      {waiting.length === 0 && <p className="muted keys-empty">no requests are waiting</p>}
      <ul className="key-rows">
        {waiting.map((r) => (
          <WaitingRow key={r.id} r={r} subs={subs.data ?? []} busy={act.isPending} onDecide={decide} />
        ))}
      </ul>
      {error && <p className="error">{error}</p>}
      {decided.length > 0 && (
        <details className="requests-decided">
          <summary className="muted">decided ({decided.length})</summary>
          <ul className="key-rows">
            {decided.map((r) => (
              <li key={r.id} className="key-row">
                <div className="key-head">
                  <span className={"request-status " + r.status}>{r.status}</span>
                  <span className="request-what">
                    <b>{r.user_name}</b>: <code>{r.query}</code> on {r.site}
                  </span>
                  <span className="spacer" />
                  <span className="muted small-note">
                    {r.decided_by ? `by ${r.decided_by}` : ""} {r.decided_ms ? new Date(Number(r.decided_ms)).toLocaleDateString() : ""}
                  </span>
                  <button className="small" title="remove from this list" onClick={() => act.mutate(() => client.deleteRequest(r.id))}>
                    remove
                  </button>
                </div>
                {r.reply && <p className="muted small-note request-note">reply: {r.reply}</p>}
              </li>
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}

function WaitingRow({
  r,
  subs,
  busy,
  onDecide,
}: {
  r: SubRequestInfo;
  subs: SubscriptionInfo[];
  busy: boolean;
  onDecide: (r: SubRequestInfo, accept: boolean, reply: string, into: SubscriptionInfo | null) => void;
}) {
  const [reply, setReply] = useState("");
  const [into, setInto] = useState("");
  const target = subs.find((s) => String(s.id) === into) ?? null;
  return (
    <li className="key-row request-row">
      <div className="key-head">
        <span className="request-what">
          <b>{r.user_name}</b> asks for <code>{r.query}</code> on <b>{r.site}</b>
        </span>
        <span className="spacer" />
        <span className="muted small-note">{new Date(Number(r.created_ms)).toLocaleDateString()}</span>
      </div>
      {r.note && <p className="muted small-note request-note">{r.note}</p>}
      <div className="request-decide">
        {subs.length > 0 && (
          <Select value={into} onChange={(e) => setInto(e.target.value)} title="on accepting, add the query to one of the subscriptions">
            <option value="">accept without adding it</option>
            {subs.map((s) => (
              <option key={s.id} value={String(s.id)}>
                add to {s.name}
              </option>
            ))}
          </Select>
        )}
        <input value={reply} onChange={(e) => setReply(e.target.value)} maxLength={500} placeholder="a word back (optional)" />
        <button className="small primary" disabled={busy} onClick={() => onDecide(r, true, reply, target)}>
          accept
        </button>
        <button className="small" disabled={busy} onClick={() => onDecide(r, false, reply, null)}>
          deny
        </button>
      </div>
    </li>
  );
}
