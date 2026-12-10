import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useClient } from "../api/context";
import Segmented from "./Segmented";
import AuditCard from "./AuditCard";
import Select from "./Select";

/// The levels the server writes its log at, least first (`LOG_LEVELS` of
/// hyrust-api-types); from `OWNER_LEVEL` on they are the owner's alone, so
/// nobody else learns what verbose logs would tell an attacker.
const LEVELS = ["errors", "warnings", "info", "verbose", "everything"];
const OWNER_LEVEL = 3;

/// A line's level: 0 error, 1 warning, 2 info, 3 debug, 4 trace.
function lineRank(line: string): number {
  switch (line.split(/\s+/)[1]) {
    case "ERROR":
      return 0;
    case "WARN":
      return 1;
    case "DEBUG":
      return 3;
    case "TRACE":
      return 4;
    default:
      return 2;
  }
}

/// The audit page: the audit log, or the server's own log (as the
/// desktop app's audit page has them, behind one switch).
export default function AuditPage({ onStatus }: { onStatus: (s: string) => void }) {
  const [which, setWhich] = useState<"audit" | "server">("audit");
  return (
    <div className="audit-page">
      <div className="audit-switch">
        <Segmented
          value={which}
          onChange={setWhich}
          label="which log"
          options={[
            { value: "audit", label: "audit log" },
            { value: "server", label: "server log" },
          ]}
        />
      </div>
      {which === "audit" ? <AuditCard full onStatus={onStatus} /> : <ServerLogCard onStatus={onStatus} />}
    </div>
  );
}

function ServerLogCard({ onStatus }: { onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const log = useQuery({ queryKey: ["server-log"], queryFn: () => client.serverLog(1000), retry: false, refetchInterval: 5000 });
  const [error, setError] = useState<string | null>(null);
  const level = useMutation({
    mutationFn: (l: string) => client.setLogLevel(l),
    onSuccess: (l) => {
      setError(null);
      qc.setQueryData(["server-log"], l);
      onStatus(`the server now logs ${l.level}`);
    },
    onError: (e) => setError((e as Error).message),
  });
  if (!log.data)
    return (
      <section className="card keys-list server-log">
        <div className="section-head">
          <h3>server log</h3>
        </div>
        <p className="muted keys-empty">{log.isLoading ? "loading" : `the server's log is for admins and the owner (${(log.error as Error | null)?.message ?? "no answer"})`}</p>
      </section>
    );
  const l = log.data;
  const allowed = l.owner ? LEVELS : LEVELS.slice(0, OWNER_LEVEL);
  const shown = Math.max(LEVELS.indexOf(l.level), 2);
  const lines = [...l.lines].reverse().filter((x) => lineRank(x) <= shown);
  return (
    <section className="card keys-list server-log">
      <div className="section-head">
        <h3>server log, newest first</h3>
        <span className="muted">{lines.length}</span>
        <span className="spacer" />
        <span className="muted small-note">level</span>
        <Select value={allowed.includes(l.level) ? l.level : allowed[allowed.length - 1]} disabled={level.isPending} onChange={(e) => level.mutate(e.target.value)}>
          {allowed.map((v) => (
            <option key={v} value={v}>
              {v}
            </option>
          ))}
        </Select>
      </div>
      {!l.owner && <p className="muted small-note">verbose and everything are the owner's</p>}
      {error && <p className="error">{error}</p>}
      {lines.length === 0 && <p className="muted keys-empty">nothing logged yet</p>}
      <div className="server-log-lines">
        {lines.map((x, i) => (
          <div key={i} className={"log-line rank-" + lineRank(x)}>
            {x}
          </div>
        ))}
      </div>
    </section>
  );
}
