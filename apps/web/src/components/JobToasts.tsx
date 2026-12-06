import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { JobInfo } from "../api/bindings/JobInfo";
import type { JobState } from "../api/bindings/JobState";
import { useClient } from "../api/context";
import { onClearToasts, setFinishedJobCards } from "../state/notifications";
import type { QueryState } from "../state/pages";
import RichText, { esc } from "./RichText";

/// Bottom-right cards, one per job that runs while this tab is open. A
/// running job shows a progress bar, its counts and an "open" button that
/// opens the job's files as a page (live, so images appear as they land).
/// A finished job keeps the button and replaces the progress with one line:
/// what completed and how it went. Cards stay until dismissed.
export default function JobToasts({ onOpenSearch }: { onOpenSearch: (q: Partial<QueryState>, name?: string) => void }) {
  const client = useClient();
  const jobs = useQuery({
    queryKey: ["jobs"],
    queryFn: () => client.jobs(),
    // job_changed events invalidate this; the interval covers a lost stream.
    refetchInterval: (q) => (q.state.data?.some((j) => !isFinal(j.state)) ? 3000 : 60_000),
  });

  // Jobs seen unfinished since this tab opened keep a card until it is
  // dismissed. The daemon keeps the notice about a finished job itself,
  // so it is in the bell's panel in every tab and after a refresh.
  const tracked = useRef<Set<number>>(new Set());
  const [dismissed, setDismissed] = useState<Set<number>>(() => new Set());
  const [, bump] = useState(0);
  useEffect(() => {
    let changed = false;
    for (const j of jobs.data ?? []) {
      if (!isFinal(j.state) && !tracked.current.has(j.id)) {
        tracked.current.add(j.id);
        changed = true;
      }
    }
    if (changed) bump((n) => n + 1);
  }, [jobs.data]);

  const cards = useMemo(
    () => (jobs.data ?? []).filter((j) => tracked.current.has(j.id) && !dismissed.has(j.id)).sort((a, b) => b.created_ms - a.created_ms),
    [jobs.data, dismissed],
  );
  const finished = cards.filter((j) => isFinal(j.state));
  useEffect(() => setFinishedJobCards(finished.length), [finished.length]);
  useEffect(() => () => setFinishedJobCards(0), []);
  const finishedIds = useRef<number[]>([]);
  finishedIds.current = finished.map((j) => j.id);
  useEffect(
    () =>
      onClearToasts(() =>
        setDismissed((d) => {
          const next = new Set(d);
          for (const id of finishedIds.current) next.add(id);
          return next;
        }),
      ),
    [],
  );
  if (cards.length === 0) return null;

  return (
    <>
      {cards.map((j) => (
        <JobToast
          key={j.id}
          job={j}
          onOpen={() => onOpenSearch({ terms: [`system:job=${j.id}`], fileDomain: "my files" }, j.name)}
          onDismiss={() => setDismissed((d) => new Set(d).add(j.id))}
        />
      ))}
    </>
  );
}

function isFinal(s: JobState): boolean {
  return s === "done" || s === "failed" || s === "cancelled";
}

function kindLabel(j: JobInfo): string {
  switch (j.kind) {
    case "subscription":
      return "subscription";
    case "gallery":
      return "gallery download";
    case "import_urls":
      return "download";
    case "import_paths":
      return "import";
    case "recover_files":
      return "file recovery";
  }
}

/// The counts in notice markup: files added are good, skipped a warning,
/// failed bad. "new" is files, not items: a gallery page is an item too.
function outcome(j: JobInfo): string {
  const parts: string[] = [];
  if (j.kind === "recover_files") parts.push(j.done > 0 ? `<good>${j.done} recovered</good>` : `<muted>none recovered</muted>`);
  else parts.push(j.files > 0 ? `<good>${j.files} new</good>` : `<muted>nothing new</muted>`);
  if (j.skipped) parts.push(`<warn>${j.skipped} skipped</warn>`);
  if (j.failed) parts.push(`<bad>${j.failed} failed</bad>`);
  const pages = j.done - j.files;
  if (pages > 0 && (j.kind === "gallery" || j.kind === "subscription")) parts.push(`<muted>${pages} ${pages === 1 ? "page" : "pages"}</muted>`);
  return parts.join(", ");
}

function JobToast({ job: j, onOpen, onDismiss }: { job: JobInfo; onOpen: () => void; onDismiss: () => void }) {
  const final = isFinal(j.state);
  const handled = j.done + j.skipped + j.failed;
  const pct = j.total > 0 ? Math.min(100, Math.round((handled / j.total) * 100)) : 0;
  const indeterminate = !final && (j.total === 0 || j.state === "queued");
  let line: string;
  const who = `<tag>${esc(j.name)}</tag> ${kindLabel(j)}`;
  if (j.state === "failed") line = `${who} <bad>failed</bad>: ${esc(j.error ?? "unknown error")}`;
  else if (j.state === "cancelled") line = `${who} <warn>cancelled</warn> after ${outcome(j)}`;
  else if (final) line = `${who} <good>completed</good>: ${outcome(j)}`;
  else if (j.state === "queued") line = "<muted>queued</muted>";
  else if (j.state === "paused") line = `<warn>paused</warn> at ${handled} of ${j.total}`;
  else line = `<b>${handled}</b> of ${j.total || "?"} · ${outcome(j)}`;

  return (
    <section className={"toast " + j.state} role="status">
      <div className="toast-head">
        {!final && <strong className="toast-title">{j.name}</strong>}
        {!final && <span className="muted">{kindLabel(j)}</span>}
        <span className="spacer" />
        <button className="small" onClick={onOpen} title="open this job's files as a page">
          open
        </button>
        {final && (
          <button className="small icon" onClick={onDismiss} title="dismiss" aria-label="dismiss">
            ×
          </button>
        )}
      </div>
      {!final && (
        <div className={"toast-bar" + (indeterminate ? " indeterminate" : "")}>
          <i style={indeterminate ? undefined : { width: `${pct}%` }} />
        </div>
      )}
      <p className="toast-line">
        <RichText text={line} />
      </p>
    </section>
  );
}
