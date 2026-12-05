import { useQuery } from "@tanstack/react-query";
import type { DaemonStatus } from "../api/bindings/DaemonStatus";
import { useClient } from "../api/context";
import { formatSize } from "./tags";

function uptime(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m ${secs % 60}s`;
}

/// What the daemon is doing right now, refreshed every few seconds: the
/// APIs and their traffic, who is connected, the downloader's network use,
/// jobs and the store.
export default function StatusPanel({ active }: { active: boolean }) {
  const client = useClient();
  const q = useQuery({ queryKey: ["status"], queryFn: () => client.status(), enabled: active, refetchInterval: active ? 5000 : false });
  const s: DaemonStatus | undefined = q.data;
  return (
    <aside className="stats-side">
      <section className="card status-card">
        <div className="status-head">
          <h3>daemon</h3>
          <span className={"status-light " + (s ? "on" : "off")} />
        </div>
        {!s && <p className="muted small-note">{q.isError ? "status needs a newer daemon" : "reading…"}</p>}
        {s && (
          <dl className="status-list">
            <dt>version</dt>
            <dd>{s.version}</dd>
            <dt>up for</dt>
            <dd>{uptime(Number(s.uptime_secs))}</dd>
            <dt>jobs</dt>
            <dd>
              {Number(s.jobs_running)} running · {Number(s.jobs_queued)} queued · {Number(s.job_workers)} workers
            </dd>
            <dt>store</dt>
            <dd>
              {formatSize(Number(s.store_bytes))} · schema {Number(s.schema_version)}
            </dd>
          </dl>
        )}
      </section>

      <section className="card status-card">
        <h3>apis</h3>
        {s?.apis.map((a) => (
          <div className="api-row" key={a.name}>
            <div className="api-head">
              <span className={"status-light " + (a.active ? "on" : "off")} />
              <b>{a.name}</b>
              <span className="muted mono">{a.bind ?? (a.active ? "" : "off")}</span>
            </div>
            <div className="api-nums">
              <span>
                <b>{Number(a.requests_last_minute)}</b> last minute
              </span>
              <span>
                <b>{Number(a.requests).toLocaleString()}</b> total
              </span>
              <span className={Number(a.errors) ? "warn" : ""}>
                <b>{Number(a.errors).toLocaleString()}</b> errors
              </span>
            </div>
          </div>
        ))}
      </section>

      <section className="card status-card">
        <h3>clients</h3>
        {s && (
          <dl className="status-list">
            <dt>live streams</dt>
            <dd>{Number(s.event_streams)}</dd>
            <dt>keys active (5 min)</dt>
            <dd>
              {Number(s.keys_active)} of {Number(s.keys_total)}
            </dd>
            <dt>hydrus sessions</dt>
            <dd>{Number(s.compat_sessions)}</dd>
          </dl>
        )}
      </section>

      <section className="card status-card">
        <h3>network</h3>
        {s && (
          <dl className="status-list">
            <dt>downloaded</dt>
            <dd>{formatSize(Number(s.net_bytes_in))}</dd>
            <dt>requests</dt>
            <dd>
              {Number(s.net_requests).toLocaleString()}
              {Number(s.net_in_flight) ? ` · ${Number(s.net_in_flight)} in flight` : ""}
            </dd>
            <dt>failed</dt>
            <dd className={Number(s.net_errors) ? "warn" : ""}>{Number(s.net_errors).toLocaleString()}</dd>
            <dt>routes</dt>
            <dd>{s.routes.length ? s.routes.join(", ") : "direct only"}</dd>
            <dt>solver</dt>
            <dd>{s.solver_configured ? "configured" : "none"}</dd>
          </dl>
        )}
      </section>
    </aside>
  );
}
