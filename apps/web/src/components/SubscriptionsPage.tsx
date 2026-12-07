import { pressable } from "./a11y";
import Select from "./Select";
import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { QueryBody } from "../api/bindings/QueryBody";
import type { SubscriptionBody } from "../api/bindings/SubscriptionBody";
import type { JobInfo } from "../api/bindings/JobInfo";
import type { SubscriptionInfo } from "../api/bindings/SubscriptionInfo";
import type { SubscriptionQuery } from "../api/bindings/SubscriptionQuery";
import type { SubscriptionRun } from "../api/bindings/SubscriptionRun";
import { useClient } from "../api/context";
import ConfirmDialog from "./ConfirmDialog";
import ImportCollectionDialog, { exportCollection, parseCollection, type SharedCollection } from "./CollectionShare";
import ContextMenu from "./ContextMenu";
import { ChevronIcon, DotsIcon, PauseIcon, PlayIcon } from "./Icons";
import RouteSelect from "./RouteSelect";
import type { QueryState } from "../state/pages";
import { distinctHues, hueStyle, tagStyle } from "../state/tagColor";

/// Subscriptions: a stack of collection panels, each collapsed to one
/// header row until opened, since a library can follow a great many things.
/// A collection is a site (downloader) plus the things you follow there;
/// its timing, limits, tags and route are settings, tucked away. Following
/// something new is one line in the panel: type it, press follow. The
/// left column is an activity log, failures first; an entry opens its
/// collection and flashes the query for a few seconds.
export default function SubscriptionsPage({
  active,
  onStatus,
  onOpenSearch,
}: {
  active: boolean;
  onStatus: (s: string) => void;
  onOpenSearch: (q: Partial<QueryState>, name?: string) => void;
}) {
  const client = useClient();
  const qc = useQueryClient();
  const subs = useQuery({
    queryKey: ["subscriptions"],
    queryFn: () => client.subscriptions(),
    enabled: active,
    refetchInterval: 60_000,
  });
  const downloaders = useQuery({
    queryKey: ["downloaders"],
    queryFn: () => client.downloaders(),
    enabled: active,
    staleTime: 60_000,
  });
  const gugs = useMemo(() => downloaders.data?.gugs.filter((g) => g.functional).map((g) => g.name) ?? [], [downloaders.data]);
  const list = useMemo(() => subs.data ?? [], [subs.data]);
  // Shares the toasts' cache: the error text of a failed check lives on
  // its job.
  const jobs = useQuery({ queryKey: ["jobs"], queryFn: () => client.jobs(), enabled: active, staleTime: 10_000 });

  const [open, setOpen] = useState<Set<number>>(() => new Set());
  const [flash, setFlash] = useState<{ sub: number; query: string } | null>(null);
  const flashTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (flashTimer.current) clearTimeout(flashTimer.current);
    },
    [],
  );
  /// Open a collection and flash one of its queries for five seconds.
  const reveal = (sub: number, query: string) => {
    setOpen((o) => new Set(o).add(sub));
    setFlash({ sub, query });
    if (flashTimer.current) clearTimeout(flashTimer.current);
    flashTimer.current = setTimeout(() => setFlash(null), 5000);
  };
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // A collection somebody sent, read from its file and waiting for a decision.
  const [shared, setShared] = useState<SharedCollection | null>(null);
  const filePick = useRef<HTMLInputElement>(null);
  const readShared = (file: File | undefined) => {
    if (!file) return;
    file
      .text()
      .then((raw) => {
        setShared(parseCollection(raw));
        setError(null);
      })
      .catch((e) => setError((e as Error).message));
  };
  const [discarding, setDiscarding] = useState<{
    jobId: number;
    label: string;
  } | null>(null);

  useEffect(() => {
    if (!active) return;
    const queries = list.reduce((a, s) => a + s.queries.length, 0);
    const running = list.flatMap((s) => s.queries).filter((q) => q.last_status === "running").length;
    onStatus(`subscriptions: ${list.length} · ${queries} queries${running ? ` · ${running} checking now` : ""}`);
  }, [active, list, onStatus]);

  const invalidate = () => void qc.invalidateQueries({ queryKey: ["subscriptions"] });
  const fail = (e: unknown) => setError((e as Error).message);

  const act = useMutation({
    mutationFn: async ({ id, action, query }: { id: number; action: "run" | "pause" | "resume" | "delete"; query?: number }) => {
      if (action === "delete") await client.deleteSubscription(id);
      else await client.subscriptionAction(id, action, query);
    },
    onSuccess: () => {
      setError(null);
      invalidate();
    },
    onError: fail,
  });

  const create = useMutation({
    mutationFn: (body: SubscriptionBody) => client.createSubscription(body),
    onSuccess: (s) => {
      setError(null);
      setCreating(false);
      setOpen((o) => new Set(o).add(s.id));
      invalidate();
    },
    onError: fail,
  });

  const update = useMutation({
    mutationFn: ({ id, body }: { id: number; body: SubscriptionBody }) => client.updateSubscription(id, body),
    onSuccess: () => {
      setError(null);
      invalidate();
    },
    onError: fail,
  });

  // Remove everything one run imported, as if the run never happened: the
  // files leave my files and the trash, their bytes go, and no deletion
  // record stays, so a later real subscription imports them again. The
  // subscription's own "seen" list is untouched; deleting the subscription
  // clears that.
  const discardRun = useMutation({
    mutationFn: async (jobId: number) => {
      const ids: number[] = [];
      for (const file_domain of ["my files", "trash"]) {
        const r = await client.search({
          scope: "all",
          terms: [`system:job=${jobId}`],
          file_domain,
          tag_domain: null,
          sort: "id",
          descending: true,
          offset: 0,
          limit: 5000,
          seed: null,
          ids_only: true,
        });
        ids.push(...r.ids);
      }
      if (!ids.length) return 0;
      const report = await client.discard(ids);
      return report.purged.length;
    },
    onSuccess: (n) => {
      setDiscarding(null);
      setError(null);
      setNotice(`removed ${n} file${n === 1 ? "" : "s"} from that run`);
      invalidate();
      void qc.invalidateQueries({ queryKey: ["search"] });
    },
    onError: (e) => {
      setDiscarding(null);
      fail(e);
    },
  });

  const busy = act.isPending || create.isPending || update.isPending;
  const showNew = subs.data !== undefined && (creating || list.length === 0);
  const queries = list.reduce((a, s) => a + s.queries.length, 0);
  const toggle = (id: number) =>
    setOpen((o) => {
      const n = new Set(o);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });

  return (
    <div className="subs-page">
      <aside className="subs-log">
        <ActivityLog
          list={list}
          jobs={jobs.data}
          onReveal={reveal}
          onOpenRun={(jobId, name) => onOpenSearch({ terms: [`system:job=${jobId}`], fileDomain: "my files" }, name)}
          onClear={(sub, startedMs) =>
            void client
              .clearSubscriptionFailures(sub, startedMs)
              .then(() => qc.invalidateQueries({ queryKey: ["subscriptions"] }))
              .catch((e) => setError((e as Error).message))
          }
        />
      </aside>
      <div className="subs-inner">
        {subs.data !== undefined && (
          <div className="subs-bar">
            <span className="muted">
              {list.length} collection{list.length === 1 ? "" : "s"} · {queries} quer{queries === 1 ? "y" : "ies"}
            </span>
            {list.length > 0 && (
              <button className="small" onClick={() => setOpen(new Set(open.size === list.length ? [] : list.map((s) => s.id)))}>
                {open.size === list.length ? "collapse all" : "expand all"}
              </button>
            )}
            <button className="small" onClick={() => filePick.current?.click()} title="bring in a collection somebody exported and sent you">
              import
            </button>
            <input
              ref={filePick}
              type="file"
              accept=".json,application/json"
              hidden
              onChange={(e) => {
                readShared(e.target.files?.[0]);
                e.target.value = "";
              }}
            />
            {list.length > 0 && (
              <button className="small primary" onClick={() => setCreating(true)} disabled={showNew}>
                + new collection
              </button>
            )}
          </div>
        )}
        {error && <p className="error">{error}</p>}
        {notice && <p className="muted small-note">{notice}</p>}
        {showNew && (
          <NewCollection
            gugs={gugs}
            first={list.length === 0}
            pending={create.isPending}
            onCancel={list.length ? () => setCreating(false) : undefined}
            onCreate={(body) => create.mutate(body)}
          />
        )}
        {list.map((s) => (
          <CollectionPanel
            key={s.id}
            sub={s}
            open={open.has(s.id)}
            flash={flash?.sub === s.id ? flash.query : null}
            onToggle={() => toggle(s.id)}
            gugs={gugs}
            busy={busy}
            onAction={(action, query) => act.mutate({ id: s.id, action, query })}
            onSave={(body) => update.mutate({ id: s.id, body })}
            onOpenRun={(jobId, name) => onOpenSearch({ terms: [`system:job=${jobId}`], fileDomain: "my files" }, name)}
            onDiscardRun={(jobId, label) => setDiscarding({ jobId, label })}
          />
        ))}
      </div>
      {shared && (
        <ImportCollectionDialog
          shared={shared}
          list={list}
          gugs={gugs}
          pending={create.isPending || update.isPending}
          onCancel={() => setShared(null)}
          onMerge={(id, body, added) =>
            update.mutate(
              { id, body },
              {
                onSuccess: () => {
                  setShared(null);
                  setOpen((o) => new Set(o).add(id));
                  setNotice(`added ${added.toLocaleString()} quer${added === 1 ? "y" : "ies"} from "${shared.name}" to "${body.name}"`);
                },
              },
            )
          }
          onCreate={(body) =>
            create.mutate(body, {
              onSuccess: () => {
                setShared(null);
                setNotice(`imported "${body.name}"${body.paused ? ": it is paused, resume it when you want it to start" : ""}`);
              },
            })
          }
        />
      )}
      {discarding && (
        <ConfirmDialog
          title={`remove the files from "${discarding.label}"?`}
          body="Deletes every file this run imported from disk, from my files and the trash, and keeps no deletion record, so a later subscription or import treats them as new. The collection still remembers the posts it has seen; delete the collection to forget those too."
          confirmLabel="remove the run's files"
          pending={discardRun.isPending}
          onConfirm={() => discardRun.mutate(discarding.jobId)}
          onCancel={() => setDiscarding(null)}
        />
      )}
    </div>
  );
}

/// The body that reproduces a subscription as it is, queries included.
export function toBody(s: SubscriptionInfo): SubscriptionBody {
  return {
    name: s.name,
    gug: s.gug,
    queries: s.queries.map(toQueryBody),
    check_period_secs: s.check_period_secs,
    initial_file_limit: s.initial_file_limit,
    periodic_file_limit: s.periodic_file_limit,
    paused: s.paused,
    params: s.params,
  };
}

function toQueryBody(q: SubscriptionQuery): QueryBody {
  return { text: q.text, name: q.name, tags: q.tags, paused: q.paused };
}

function splitTags(s: string): string[] {
  return s
    .split(",")
    .map((t) => t.trim())
    .filter(Boolean);
}

function fmtIn(t: number | null): string {
  if (t === null) return "now";
  const secs = Math.round((t - Date.now()) / 1000);
  if (secs <= 0) return "now";
  if (secs < 3600) return `in ${Math.max(1, Math.floor(secs / 60))} min`;
  if (secs < 48 * 3600) return `in ${Math.floor(secs / 3600)} h`;
  return `in ${Math.floor(secs / 86400)} days`;
}

function fmtAgo(t: number | null): string {
  if (t === null) return "never";
  const secs = Math.round((Date.now() - t) / 1000);
  if (secs < 60) return "just now";
  if (secs < 3600) return `${Math.floor(secs / 60)} min ago`;
  if (secs < 48 * 3600) return `${Math.floor(secs / 3600)} h ago`;
  return `${Math.floor(secs / 86400)} days ago`;
}

const PERIODS: [number, string][] = [
  [0, "automatically, by how much it finds"],
  [3600, "every hour"],
  [6 * 3600, "every 6 hours"],
  [12 * 3600, "every 12 hours"],
  [86400, "daily"],
  [3 * 86400, "every 3 days"],
  [7 * 86400, "weekly"],
];

function timingLabel(secs: number): string {
  if (secs === 0) return "checks automatically";
  const p = PERIODS.find(([s]) => s === secs);
  if (p) return p[0] === 86400 ? "checks daily" : `checks ${p[1]}`;
  if (secs % 86400 === 0) return `checks every ${secs / 86400} days`;
  if (secs % 3600 === 0) return `checks every ${secs / 3600} hours`;
  return `checks every ${Math.round(secs / 60)} minutes`;
}

type RowState = "checking" | "paused" | "dormant" | "failed" | "fresh" | "ok";

/// The colour of a whole collection: what its header gradient says at a glance.
type CollectionState = "checking" | "paused" | "failed" | "dormant" | "empty" | "active";

function collectionState(s: SubscriptionInfo): CollectionState {
  if (s.queries.some((q) => q.last_status === "running")) return "checking";
  if (s.paused) return "paused";
  if (s.queries.length === 0) return "empty";
  if (s.queries.some((q) => !q.paused && (q.last_status === "failed" || q.last_status === "cancelled"))) return "failed";
  if (s.queries.every((q) => q.dead || q.paused)) return s.queries.some((q) => q.dead) ? "dormant" : "paused";
  return "active";
}

function stateHint(state: CollectionState) {
  switch (state) {
    case "checking":
      return "checking now";
    case "paused":
      return "paused: nothing in it is checked";
    case "failed":
      return "a check failed; see the log on the left";
    case "dormant":
      return "dormant: nothing new in months";
    case "empty":
      return "nothing followed yet";
    case "active":
      return "active";
  }
}

function stateOf(q: SubscriptionQuery, sub: SubscriptionInfo): RowState {
  if (q.last_status === "running") return "checking";
  if (sub.paused || q.paused) return "paused";
  // Stopped for the day's bandwidth: it resumes on its own, so it is
  // healthy, just waiting.
  if (q.last_status === "bandwidth") return "ok";
  if (q.dead) return "dormant";
  if (q.last_status === "failed" || q.last_status === "cancelled") return "failed";
  if (!q.last_check_ms) return "fresh";
  return "ok";
}

/// What a running check is doing right now, from its job.
function liveOf(job: JobInfo | undefined): string {
  if (!job) return "starting";
  if (job.state === "queued") return "waiting for a free download slot";
  if (job.state === "paused") return "paused in downloads";
  if (job.total === 0) return "reading the gallery";
  const handled = job.done + job.skipped + job.failed;
  const parts = [`${handled} of ${job.total} posts`];
  if (job.files > 0) parts.push(`${job.files} new`);
  if (job.failed > 0) parts.push(`${job.failed} failed`);
  return parts.join(" · ");
}

/// One plain sentence about where a query stands.
function describe(q: SubscriptionQuery, state: RowState, job?: JobInfo, reason?: string | null) {
  // The four things Hydrus lists per query: last new file, last check,
  // next check, file velocity.
  const pace =
    q.velocity_window_secs > 0
      ? `${q.velocity_files} file${q.velocity_files === 1 ? "" : "s"} in the last ${Math.max(1, Math.round(q.velocity_window_secs / 86400))} day${Math.round(q.velocity_window_secs / 86400) === 1 ? "" : "s"}`
      : null;
  const lastNew = q.last_new_file_ms ? `last new file ${fmtAgo(q.last_new_file_ms)}` : "no new files yet";
  const lastCheck = q.last_check_ms ? `last check ${fmtAgo(q.last_check_ms)}` : "not checked yet";
  const next =
    state === "paused"
      ? "next check when resumed"
      : state === "dormant"
        ? "no check planned"
        : state === "checking"
          ? null
          : q.next_check_ms
            ? `next check ${fmtIn(q.next_check_ms)}`
            : null;
  const facts = [lastNew, lastCheck, next, pace].filter(Boolean).join(" · ");
  switch (state) {
    case "checking":
      return (
        <>
          checking now… <b>{liveOf(job)}</b> · {facts}
        </>
      );
    case "dormant":
      return <>dormant: nothing new for three months. check now to start following it again. · {facts}</>;
    case "failed":
      return (
        <>
          last check <b>{q.last_status}</b> {fmtAgo(q.last_check_ms)}
          {reason ? (
            <>
              : <span className="q-reason">{reason}</span>
            </>
          ) : null}{" "}
          · tries again {fmtIn(q.next_check_ms)} · {lastNew}
          {pace ? ` · ${pace}` : ""}
        </>
      );
    default:
      return <>{facts}</>;
  }
}

/// One line for a collapsed collection: how many things it follows and
/// when the next one is due.
// How hot a collection runs: files per day over the queries' velocity
// windows, on a log scale where one file a day is "hot".
function heatOf(s: SubscriptionInfo) {
  // Each query's own pace, summed: a query found `velocity_files` over its
  // own `velocity_window_secs`, so windows must not be mixed.
  let files = 0;
  let perDay = 0;
  for (const q of s.queries) {
    files += q.velocity_files;
    if (q.velocity_window_secs > 0) perDay += q.velocity_files / (q.velocity_window_secs / 86400);
  }
  const score = perDay <= 0 ? 0 : Math.min(1, Math.max(0, (Math.log10(perDay) + 2) / 3));
  const word = score === 0 ? "cold" : score < 0.35 ? "cool" : score < 0.6 ? "warm" : score < 0.85 ? "hot" : "blazing";
  const rate =
    perDay >= 10
      ? `${Math.round(perDay)} a day`
      : perDay >= 1
        ? `${perDay.toFixed(1)} a day`
        : perDay * 7 >= 1
          ? `${(perDay * 7).toFixed(1)} a week`
          : perDay > 0
            ? `${(perDay * 30).toFixed(1)} a month`
            : "nothing lately";
  return { files, perDay, score, word, rate };
}

const STRIP_DAYS = 90;

/// A flame that glows with the collection's pace, and a 90-day strip
/// where every check is a tick placed by when it ran: tall for many new
/// files, flat for none, red when it failed. Density is frequency, height
/// is amount.
function HeatGlyph({ s }: { s: SubscriptionInfo }) {
  const heat = heatOf(s);
  const now = Date.now();
  const W = 168;
  const H = 26;
  const base = 22;
  const runs = s.history.filter((r) => now - r.started_ms < STRIP_DAYS * 86400_000);
  const maxFiles = Math.max(1, ...runs.map((r) => r.new_files));
  const failed = runs.filter((r) => r.status === "failed" || r.status === "cancelled").length;
  const title = [
    `${heat.word}: ${heat.rate}, ${heat.files} file${heat.files === 1 ? "" : "s"} found lately across ${s.queries.length} quer${s.queries.length === 1 ? "y" : "ies"}`,
    `${runs.length} check${runs.length === 1 ? "" : "s"} in the last ${STRIP_DAYS} days${failed ? `, ${failed} failed` : ""}`,
  ].join("\n");
  // Flame colour: grey when cold, deepening from amber to orange-red as it heats.
  const hue = 42 - 28 * heat.score;
  const outer = heat.score === 0 ? "var(--muted)" : `hsl(${hue} 92% ${48 + 10 * heat.score}%)`;
  const core = `hsl(${hue + 14} 100% ${72 + 20 * heat.score}%)`;
  return (
    <div className={"heat heat-" + heat.word} title={title} aria-label={title}>
      <svg className="flame" viewBox="0 0 24 28" width="20" height="24" aria-hidden>
        <path d="M12 1.5C12 1.5 4 10.5 4 17a8 8 0 0 0 16 0c0-6.5-8-15.5-8-15.5Z" fill={outer} opacity={0.3 + 0.7 * heat.score} />
        <path
          d="M12 12c0 0-4 4.6-4 7.6a4 4 0 0 0 8 0c0-3-4-7.6-4-7.6Z"
          fill={core}
          opacity={heat.score}
          style={{ transformOrigin: "12px 24px", transform: `scale(${0.6 + 0.6 * heat.score})` }}
        />
      </svg>
      <div className="heat-text">
        <strong>{heat.word}</strong>
        <span>{heat.rate}</span>
      </div>
      <svg className="strip" viewBox={`0 0 ${W} ${H}`} width={W} height={H} aria-hidden>
        <line x1="0" y1={base + 0.5} x2={W} y2={base + 0.5} className="strip-base" />
        {[30, 60].map((d) => (
          <line key={d} x1={(1 - d / STRIP_DAYS) * W} y1={base + 1} x2={(1 - d / STRIP_DAYS) * W} y2={base + 4} className="strip-mark" />
        ))}
        {runs.map((r, i) => {
          const age = (now - r.started_ms) / 86400_000;
          const x = Math.max(1, Math.min(W - 1, (1 - age / STRIP_DAYS) * W));
          const running = r.finished_ms === null;
          const bad = r.status === "failed" || r.status === "cancelled";
          const h = running ? 12 : bad ? 7 : r.new_files === 0 ? 2.5 : 5 + 15 * Math.sqrt(r.new_files / maxFiles);
          const cls = running ? "tick running" : bad ? "tick bad" : r.new_files === 0 ? "tick idle" : "tick";
          return <rect key={i} x={x - 1.25} y={base - h} width="2.5" height={h} rx="1.2" className={cls} opacity={0.4 + 0.6 * (1 - age / STRIP_DAYS)} />;
        })}
        {runs.length === 0 && (
          <text x={W / 2} y={base - 7} textAnchor="middle" className="strip-empty">
            no checks here yet
          </text>
        )}
      </svg>
    </div>
  );
}

/// A query's text, one coloured span per tag (a leading "-" excludes).
function QueryTerms({ text }: { text: string }) {
  const terms = text.split(/\s+/).filter(Boolean);
  const hues = distinctHues(terms.map((t) => t.replace(/^-/, "")));
  return (
    <>
      {terms.map((t, i) => (
        <span key={i} className="term" style={hueStyle(hues[i]!)}>
          {i > 0 ? " " : ""}
          {t}
        </span>
      ))}
    </>
  );
}

function summarise(s: SubscriptionInfo): string {
  const n = s.queries.length;
  const count = n === 0 ? "nothing followed yet" : `${n} quer${n === 1 ? "y" : "ies"}`;
  if (s.paused) return `${count} · paused`;
  if (s.queries.some((q) => q.last_status === "running")) return `${count} · checking now`;
  const due = s.queries.filter((q) => !q.paused && !q.dead).map((q) => q.next_check_ms ?? 0);
  if (!due.length) return count;
  return `${count} · next check ${fmtIn(Math.min(...due))}`;
}

/// The activity log: failed checks first, with the job's error, then
/// every recent check across collections, newest first.
function ActivityLog({
  list,
  jobs,
  onReveal,
  onOpenRun,
  onClear,
}: {
  list: SubscriptionInfo[];
  jobs: JobInfo[] | undefined;
  onReveal: (sub: number, query: string) => void;
  onOpenRun: (jobId: number, name: string) => void;
  /// Clear failed checks from "needs attention": one of a subscription's, or (no time given) all of them.
  onClear: (sub: number, startedMs?: number) => void;
}) {
  const entries = useMemo(() => {
    const all = list.flatMap((s) => s.history.map((r) => ({ r, s })));
    all.sort((a, b) => b.r.started_ms - a.r.started_ms);
    return all;
  }, [list]);
  const errors = useMemo(() => new Map((jobs ?? []).filter((j) => j.error).map((j) => [j.id, j.error!])), [jobs]);
  // A failure needs attention until someone clears it or the same query has
  // a later check that went through: then it is settled and leaves by itself.
  const failures = entries
    .filter(
      (e) =>
        e.r.status === "failed" &&
        !e.r.cleared &&
        !e.s.history.some((o) => o.query === e.r.query && o.started_ms > e.r.started_ms && (o.status === "done" || o.status === "bandwidth")),
    )
    .slice(0, 10);
  const failedSubs = [...new Set(failures.map((e) => e.s.id))];
  const recent = entries.slice(0, 40);
  const label = (s: SubscriptionInfo, r: SubscriptionRun) => {
    const q = s.queries.find((x) => x.text === r.query);
    return `${s.name}: ${q?.name || r.query}`;
  };
  const entry = ({ r, s }: { r: SubscriptionRun; s: SubscriptionInfo }, withError: boolean) => (
    <li className={"log-entry " + r.status} key={`${r.job_id}-${withError}`}>
      <span className={"state-dot " + (r.status === "done" ? "done" : r.status === "running" ? "working" : r.status === "bandwidth" ? "skipped" : "failed")} />
      <div className="log-main">
        <button className="what" onClick={() => onReveal(s.id, r.query)} title="show this query">
          {label(s, r)}
        </button>
        <span className="meta">
          {fmtAgo(r.started_ms)} ·{" "}
          {r.status === "done" ? `${r.new_files} new` : r.status === "bandwidth" ? `${r.new_files} new, then paused to stay within the download limits` : r.status}
        </span>
        {/* Not a failure: which limit it was, how much is left and when it carries on. */}
        {!withError && r.status === "bandwidth" && r.error && (
          <span className="note" title={r.error}>
            {r.error}
          </span>
        )}
        {withError && (r.error ?? errors.get(r.job_id)) && (
          <span className="err" title={r.error ?? errors.get(r.job_id)}>
            {r.error ?? errors.get(r.job_id)}
          </span>
        )}
      </div>
      <button className="link small" onClick={() => onOpenRun(r.job_id, label(s, r))} title="open this run's files as a page">
        open
      </button>
      {withError && (
        <button className="link small" onClick={() => onClear(s.id, r.started_ms)} title="take this off the list">
          clear
        </button>
      )}
    </li>
  );
  return (
    <>
      <section className="card log-card attention">
        <div className="log-head">
          <h3>needs attention</h3>
          {failures.length > 0 && (
            <button className="link small" onClick={() => failedSubs.forEach((id) => onClear(id))} title="take every failed check off the list">
              clear all
            </button>
          )}
        </div>
        {failures.length === 0 ? <p className="log-empty">no failed checks</p> : <ul className="log-list">{failures.map((e) => entry(e, true))}</ul>}
      </section>
      <section className="card log-card">
        <h3>recent checks</h3>
        {recent.length === 0 ? <p className="log-empty">nothing has been checked yet</p> : <ul className="log-list">{recent.map((e) => entry(e, false))}</ul>}
      </section>
    </>
  );
}

function CollectionPanel({
  sub: s,
  open,
  flash,
  onToggle,
  gugs,
  busy,
  onAction,
  onSave,
  onOpenRun,
  onDiscardRun,
}: {
  sub: SubscriptionInfo;
  open: boolean;
  /// Text of a query to flash and scroll to.
  flash: string | null;
  onToggle: () => void;
  gugs: string[];
  busy: boolean;
  onAction: (a: "run" | "pause" | "resume" | "delete", query?: number) => void;
  onSave: (body: SubscriptionBody) => void;
  onOpenRun: (jobId: number, name: string) => void;
  onDiscardRun: (jobId: number, label: string) => void;
}) {
  const [settings, setSettings] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [editing, setEditing] = useState<number | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; above?: number; i: number } | null>(null);
  const root = useRef<HTMLElement>(null);
  useEffect(() => {
    if (flash) root.current?.querySelector(".q-row.flash")?.scrollIntoView({ block: "center", behavior: "smooth" });
  }, [flash]);
  const checking = s.queries.some((q) => q.last_status === "running");
  // The jobs behind running checks, for what each is doing right now.
  const client = useClient();
  const jobs = useQuery({ queryKey: ["jobs"], queryFn: () => client.jobs(), enabled: checking, staleTime: 5_000, refetchInterval: checking ? 5_000 : false });
  const jobOf = (q: SubscriptionQuery) => (q.last_job_id == null ? undefined : jobs.data?.find((j) => Number(j.id) === Number(q.last_job_id)));
  // Why a query's last check failed: the newest run of it that gave a reason.
  const reasonOf = (q: SubscriptionQuery) => s.history.find((r) => r.query === q.text && r.finished_ms != null)?.error ?? null;
  const bodies = useMemo(() => s.queries.map(toQueryBody), [s.queries]);
  const label = (q: SubscriptionQuery) => `${s.name}: ${q.name || q.text}`;
  const setQueries = (queries: QueryBody[]) => onSave({ ...toBody(s), queries });
  const replaceQuery = (i: number, q: QueryBody) => setQueries(bodies.map((b, j) => (j === i ? q : b)));

  const facts = [
    s.gug,
    timingLabel(s.check_period_secs),
    `${s.initial_file_limit || "all"} files on the first check, ${s.periodic_file_limit || "all"} after`,
    s.params.route ? `via ${s.params.route}` : null,
    s.params.tags.length ? `${s.params.tags.length} tag${s.params.tags.length === 1 ? "" : "s"} on every file` : null,
    s.params.archived ? "skips the inbox" : null,
  ].filter(Boolean) as string[];

  const menuQuery = menu ? s.queries[menu.i] : undefined;

  return (
    <section ref={root} className={"card sub-panel tint-" + collectionState(s) + (s.paused ? " paused" : "") + (open ? " open" : " closed")}>
      <header className="sub-hero" onClick={onToggle} {...pressable(onToggle)} aria-expanded={open} title={stateHint(collectionState(s))}>
        <span className={"chev" + (open ? " open" : "")}>
          <ChevronIcon />
        </span>
        <div className="sub-title">
          <h2>{s.name}</h2>
          <div className="facts">{open ? facts.map((f, i) => <span key={i}>{f}</span>) : <span>{summarise(s)}</span>}</div>
        </div>
        <HeatGlyph s={s} />
        <div className="actions" role="presentation" onClick={(e) => e.stopPropagation()}>
          <button
            className="small"
            onClick={() => onAction("run")}
            disabled={busy || checking || s.queries.length === 0}
            title="check every query in this collection now"
          >
            <PlayIcon /> check all
          </button>
          {s.paused ? (
            <button className="small on toggle" onClick={() => onAction("resume")} disabled={busy} title="resume checking this collection">
              <PlayIcon /> resume
            </button>
          ) : (
            <button className="small toggle" onClick={() => onAction("pause")} disabled={busy} title="stop checking this collection">
              <PauseIcon /> pause
            </button>
          )}
          <button className={"small" + (settings ? " on" : "")} onClick={() => setSettings((v) => !v)}>
            settings
          </button>
          <button className="small" onClick={() => exportCollection(s)} title="save this collection as a file to send to somebody: the site and what it follows, nothing of your library">
            export
          </button>
        </div>
      </header>
      {/* settings open by themselves: a collapsed collection shows them without its queries */}
      {settings && (
        <CollectionSettings
          sub={s}
          gugs={gugs}
          pending={busy}
          onCancel={() => setSettings(false)}
          onSave={(body) => {
            onSave(body);
            setSettings(false);
          }}
          onDelete={() => setConfirmDelete(true)}
        />
      )}
      {open && <FollowBox pending={busy} onFollow={(q) => setQueries([...bodies, q])} />}
      {open && (
        <div className="q-list">
          {s.queries.length === 0 && <p className="q-empty">nothing followed yet. type what you want to follow above.</p>}
          {s.queries.map((q, i) => {
            const state = stateOf(q, s);
            return editing === i ? (
              <div className={"q-row editing " + state} key={i}>
                <QueryEditor
                  initial={bodies[i]!}
                  pending={busy}
                  onCancel={() => setEditing(null)}
                  onSave={(body) => {
                    replaceQuery(i, body);
                    setEditing(null);
                  }}
                />
              </div>
            ) : (
              <div className={"q-row " + state + (flash === q.text ? " flash" : "")} key={i}>
                <div className="q-main">
                  <div className="q-title">
                    <span>{q.name ? q.name : <QueryTerms text={q.text} />}</span>
                    {q.name && (
                      <span className="raw">
                        <QueryTerms text={q.text} />
                      </span>
                    )}
                    {q.tags.map((t) => (
                      <span className="q-tag" key={t} style={tagStyle(t)}>
                        {t}
                      </span>
                    ))}
                  </div>
                  <div className="q-status">{describe(q, state, jobOf(q), reasonOf(q))}</div>
                </div>
                <div className="q-actions">
                  <button
                    className="small"
                    onClick={() => onAction("run", i)}
                    disabled={busy || state === "checking"}
                    title={q.dead ? "check now and start following again" : "check this now"}
                  >
                    <PlayIcon /> check now
                  </button>
                  <button
                    className="small toggle"
                    onClick={() => replaceQuery(i, { ...bodies[i]!, paused: !q.paused })}
                    disabled={busy}
                    title={q.paused ? "resume" : "pause"}
                  >
                    {q.paused ? <PlayIcon /> : <PauseIcon />}
                    {q.paused ? "resume" : "pause"}
                  </button>
                  <button
                    className="small icon"
                    aria-label="more"
                    title="more"
                    onClick={(e) => {
                      const r = e.currentTarget.getBoundingClientRect();
                      setMenu({ x: r.right - 260, y: r.bottom + 4, above: r.top, i });
                    }}
                  >
                    <DotsIcon />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}
      {open && s.history.length > 0 && (
        <details className="sub-runs">
          <summary>
            recent checks · {s.history.length} run
            {s.history.length === 1 ? "" : "s"}
          </summary>
          <ul className="fade-list">
            {s.history.slice(0, 20).map((r) => (
              <li key={r.job_id}>
                <span className="muted">{new Date(r.started_ms).toLocaleString()}</span> {r.query} · {r.status}
                {r.status === "done" || r.status === "bandwidth" ? ` · ${r.new_files} new` : ""}
                {r.status === "bandwidth" && r.error ? ` · ${r.error}` : ""}{" "}
                <button className="link small" onClick={() => onOpenRun(r.job_id, `${s.name}: ${r.query}`)}>
                  open
                </button>{" "}
                <button className="link small" onClick={() => onDiscardRun(r.job_id, `${s.name}: ${r.query}`)}>
                  remove its files
                </button>
              </li>
            ))}
          </ul>
        </details>
      )}
      {menu && menuQuery && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          above={menu.above}
          onClose={() => setMenu(null)}
          sections={[
            {
              items: [
                {
                  label: "edit name, text and tags",
                  action: () => setEditing(menu.i),
                },
                {
                  label: "open last run",
                  disabled: menuQuery.last_job_id === null,
                  action: () => onOpenRun(menuQuery.last_job_id!, label(menuQuery)),
                },
                {
                  label: "remove the last run's files",
                  disabled: menuQuery.last_job_id === null,
                  action: () => onDiscardRun(menuQuery.last_job_id!, label(menuQuery)),
                },
              ],
            },
            {
              items: [
                {
                  label: "stop following",
                  danger: true,
                  action: () => setQueries(bodies.filter((_, j) => j !== menu.i)),
                },
              ],
            },
          ]}
        />
      )}
      {confirmDelete && (
        <ConfirmDialog
          title={`delete "${s.name}"?`}
          body={`Removes this collection and its ${s.queries.length} quer${s.queries.length === 1 ? "y" : "ies"}, and forgets what they have seen. Files already imported stay in the library.`}
          confirmLabel="delete the collection"
          pending={busy}
          onConfirm={() => onAction("delete")}
          onCancel={() => setConfirmDelete(false)}
        />
      )}
    </section>
  );
}

/// One line to follow something new: the text, and optionally a display
/// name and tags for just this query.
function FollowBox({ pending, onFollow }: { pending: boolean; onFollow: (q: QueryBody) => void }) {
  const [text, setText] = useState("");
  const [name, setName] = useState("");
  const [tags, setTags] = useState("");
  const [more, setMore] = useState(false);
  const submit = () => {
    if (!text.trim()) return;
    onFollow({
      text: text.trim(),
      name: name.trim(),
      tags: splitTags(tags),
      paused: false,
    });
    setText("");
    setName("");
    setTags("");
    setMore(false);
  };
  return (
    <form
      className="follow"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <input
        className="big"
        value={text}
        onChange={(e) => setText(e.target.value)}
        placeholder="follow something new: tags, an artist, a creator id…"
        spellCheck={false}
      />
      <button type="button" className={"small link" + (more ? " on" : "")} onClick={() => setMore((v) => !v)}>
        {more ? "fewer options" : "options"}
      </button>
      <button type="submit" className="primary" disabled={pending || !text.trim()}>
        follow
      </button>
      {more && (
        <div className="follow-options">
          <label>
            display name
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="shown instead of the text" />
          </label>
          <label>
            extra tags for its files, comma separated
            <input value={tags} onChange={(e) => setTags(e.target.value)} placeholder="creator:someone" />
          </label>
        </div>
      )}
    </form>
  );
}

/// Edit one query in place.
function QueryEditor({ initial, pending, onCancel, onSave }: { initial: QueryBody; pending: boolean; onCancel: () => void; onSave: (q: QueryBody) => void }) {
  const [text, setText] = useState(initial.text);
  const [name, setName] = useState(initial.name);
  const [tags, setTags] = useState(initial.tags.join(", "));
  return (
    <div className="q-edit">
      <label>
        query text
        <input value={text} onChange={(e) => setText(e.target.value)} autoFocus spellCheck={false} />
      </label>
      <label>
        display name
        <input value={name} onChange={(e) => setName(e.target.value)} placeholder="shown instead of the text" />
      </label>
      <label>
        extra tags, comma separated
        <input value={tags} onChange={(e) => setTags(e.target.value)} placeholder="creator:someone" />
      </label>
      <div className="row">
        <button
          className="small primary"
          disabled={pending || !text.trim()}
          onClick={() =>
            onSave({
              ...initial,
              text: text.trim(),
              name: name.trim(),
              tags: splitTags(tags),
            })
          }
        >
          save
        </button>
        <button className="small" onClick={onCancel}>
          cancel
        </button>
      </div>
    </div>
  );
}

/// The collection's settings: site, route, timing, limits, tags.
function CollectionSettings({
  sub: s,
  gugs,
  pending,
  onCancel,
  onSave,
  onDelete,
}: {
  sub: SubscriptionInfo;
  gugs: string[];
  pending: boolean;
  onCancel: () => void;
  onSave: (body: SubscriptionBody) => void;
  onDelete: () => void;
}) {
  const [name, setName] = useState(s.name);
  const [gug, setGug] = useState(s.gug);
  const [period, setPeriod] = useState(s.check_period_secs);
  const [initialLimit, setInitialLimit] = useState(s.initial_file_limit);
  const [periodicLimit, setPeriodicLimit] = useState(s.periodic_file_limit);
  const [tags, setTags] = useState(s.params.tags.join(", "));
  const [archived, setArchived] = useState(s.params.archived);
  const [route, setRoute] = useState<string | null>(s.params.route ?? null);
  const options = gugs.includes(gug) ? gugs : [gug, ...gugs];
  return (
    <div className="sub-settings">
      <div className="grid">
        <label>
          name
          <input value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <label>
          site
          <Select value={gug} onChange={(e) => setGug(e.target.value)}>
            {options.map((g) => (
              <option key={g} value={g}>
                {g}
              </option>
            ))}
          </Select>
        </label>
        <label>
          network route
          <RouteSelect value={route} onChange={setRoute} />
        </label>
        <label>
          check timing
          <Select value={period} onChange={(e) => setPeriod(Number(e.target.value))}>
            {PERIODS.map(([secs, text]) => (
              <option key={secs} value={secs}>
                {text}
              </option>
            ))}
          </Select>
        </label>
        <label>
          files on the first check (0 = all)
          <input type="number" min={0} value={initialLimit} onChange={(e) => setInitialLimit(Number(e.target.value))} />
        </label>
        <label>
          files on later checks (0 = all)
          <input type="number" min={0} value={periodicLimit} onChange={(e) => setPeriodicLimit(Number(e.target.value))} />
        </label>
        <label className="wide">
          tags on every file, comma separated
          <input value={tags} onChange={(e) => setTags(e.target.value)} placeholder="subscription:favourites" />
        </label>
        <label className="inline">
          <input type="checkbox" checked={archived} onChange={(e) => setArchived(e.target.checked)} /> skip the inbox
        </label>
      </div>
      <div className="row">
        <button
          className="small primary"
          disabled={pending || !name.trim() || !gug}
          onClick={() =>
            onSave({
              ...toBody(s),
              name: name.trim(),
              gug,
              check_period_secs: period,
              initial_file_limit: initialLimit,
              periodic_file_limit: periodicLimit,
              params: { ...s.params, tags: splitTags(tags), archived, route },
            })
          }
        >
          save
        </button>
        <button className="small" onClick={onCancel}>
          cancel
        </button>
        <span className="spacer" />
        <button className="small danger" onClick={onDelete}>
          delete collection
        </button>
      </div>
    </div>
  );
}

/// A new collection: a name, a site, and optionally the first thing to
/// follow, so one form gets a subscription running.
function NewCollection({
  gugs,
  first,
  pending,
  onCancel,
  onCreate,
}: {
  gugs: string[];
  first: boolean;
  pending: boolean;
  onCancel?: () => void;
  onCreate: (body: SubscriptionBody) => void;
}) {
  const [name, setName] = useState("");
  const [gug, setGug] = useState(gugs[0] ?? "");
  const [route, setRoute] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  useEffect(() => {
    if (!gug && gugs.length) setGug(gugs[0]!);
  }, [gugs, gug]);
  const submit = () =>
    onCreate({
      name: name.trim(),
      gug,
      queries: query.trim() ? [{ text: query.trim(), name: "", tags: [], paused: false }] : [],
      check_period_secs: 0,
      initial_file_limit: 100,
      periodic_file_limit: 100,
      paused: false,
      params: {
        tags: [],
        tag_service: null,
        archived: false,
        allow_deleted: false,
        gug: null,
        query: null,
        file_limit: 0,
        parsed_tag_service: null,
        subscription: null,
        query_index: null,
        route,
        seen_files: [],
        seen_title: null,
        find_original: null,
        seen_site: null,
      },
    });
  return (
    <section className="card subs-new">
      <h2>{first ? "follow your first thing" : "new collection"}</h2>
      <p className="muted">
        A collection is one site and the things you follow there. Hyrust checks each one on its own, as often as it finds something new, and downloads only what
        it has not seen. Timing, limits and tags can be changed later in the collection's settings.
      </p>
      <form
        className="grid"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim() && gug) submit();
        }}
      >
        <label>
          name
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="favourite artists" autoFocus />
        </label>
        <label>
          site
          <Select value={gug} onChange={(e) => setGug(e.target.value)}>
            {gugs.map((g) => (
              <option key={g} value={g}>
                {g}
              </option>
            ))}
          </Select>
        </label>
        <label>
          network route
          <RouteSelect value={route} onChange={setRoute} />
        </label>
        <label className="wide">
          first thing to follow (optional)
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="tags, an artist, a creator id…" spellCheck={false} />
        </label>
        <div className="row wide">
          <button type="submit" className="primary" disabled={pending || !name.trim() || !gug}>
            {query.trim() ? "create and follow" : "create"}
          </button>
          {onCancel && (
            <button type="button" onClick={onCancel}>
              cancel
            </button>
          )}
        </div>
      </form>
    </section>
  );
}
