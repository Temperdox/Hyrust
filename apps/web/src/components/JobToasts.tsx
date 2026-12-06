import { useEffect, useMemo, useRef, useState } from "react";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import type { JobInfo } from "../api/bindings/JobInfo";
import type { JobState } from "../api/bindings/JobState";
import { useClient } from "../api/context";
import type { QueryState } from "../state/pages";
import { dismiss as dismissNotice, useNotices } from "../state/notifications";
import { useStreamMode } from "../state/streamMode";
import RichText, { esc } from "./RichText";

/// What this browser has acknowledged of the finished downloads: all that
/// ended up to `since`, and the ones dismissed one by one after it. Kept
/// in the browser, so a refresh does not bring a dismissed one back nor
/// lose one not yet looked at.
interface Acknowledged {
  since: number;
  ids: number[];
}
const ACK_KEY = "hyrust.downloads.acknowledged";
function loadAcknowledged(): Acknowledged {
  try {
    const a = JSON.parse(localStorage.getItem(ACK_KEY) ?? "null");
    if (a && typeof a.since === "number" && Array.isArray(a.ids)) return { since: a.since, ids: a.ids.filter((n: unknown) => typeof n === "number") };
  } catch {
    // unreadable: start again from now
  }
  // The first time: what finished before now is not news.
  const fresh = { since: Date.now(), ids: [] };
  saveAcknowledged(fresh);
  return fresh;
}
function saveAcknowledged(a: Acknowledged) {
  try {
    localStorage.setItem(ACK_KEY, JSON.stringify(a));
  } catch {
    // private mode: it lasts as long as the tab
  }
}

/// A finished job worth a card: not a subscription check that found
/// nothing and failed nothing.
function isNews(j: JobInfo): boolean {
  return !(j.kind === "subscription" && j.state === "done" && j.files === 0 && j.failed === 0);
}

/// The footer's downloads pill and the panel it opens. The pill is always
/// there ("No new downloads yet" when it has nothing to show); a job has
/// a card in it while it runs and after it ends, until that is dismissed:
/// what came in and has not been looked at yet is one click away, also
/// after a refresh. It counts the running jobs and their progress over
/// the newest picture those jobs brought in (darkened; left out in stream
/// mode). A click opens a panel above it with one card per job, scrolling
/// inside the panel however many there are; a click outside it, Escape,
/// or the pill again closes it. A running job's card has a progress bar,
/// its counts and an "open" button that opens the job's files as a page;
/// a finished one says how it went and stays until dismissed.
export default function Downloads({ onOpenSearch }: { onOpenSearch: (q: Partial<QueryState>, name?: string) => void }) {
  const client = useClient();
  const jobs = useQuery({
    queryKey: ["jobs"],
    queryFn: () => client.jobs(),
    // job_changed events invalidate this; the interval covers a lost stream.
    refetchInterval: (q) => (q.state.data?.some((j) => !isFinal(j.state)) ? 3000 : 60_000),
  });

  // A job's notice in the bell's panel goes when its card here is cleared:
  // one acknowledgement, not two.
  const notices = useNotices();
  const clearNotices = (jobIds: number[]) => {
    for (const n of notices) if (n.job != null && jobIds.includes(n.job)) dismissNotice(n.id);
  };

  const [ack, setAck] = useState<Acknowledged>(loadAcknowledged);
  const acknowledge = (next: Acknowledged) => {
    setAck(next);
    saveAcknowledged(next);
  };
  // Another tab dismissed something: follow it.
  useEffect(() => {
    const changed = (e: StorageEvent) => {
      if (e.key === ACK_KEY) setAck(loadAcknowledged());
    };
    window.addEventListener("storage", changed);
    return () => window.removeEventListener("storage", changed);
  }, []);

  // Running first, then the newest.
  const cards = useMemo(
    () =>
      (jobs.data ?? [])
        .filter((j) => !isFinal(j.state) || (isNews(j) && j.updated_ms > ack.since && !ack.ids.includes(j.id)))
        .sort((a, b) => Number(isFinal(a.state)) - Number(isFinal(b.state)) || b.updated_ms - a.updated_ms),
    [jobs.data, ack],
  );
  const running = cards.filter((j) => !isFinal(j.state));
  const finished = cards.filter((j) => isFinal(j.state));

  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => {
      if (!wrap.current?.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("keydown", key);
    };
  }, [open]);
  useEffect(() => {
    if (cards.length === 0) setOpen(false);
  }, [cards.length]);

  // The newest picture of the first card that brought any in (a running
  // job before a finished one). Never in stream mode, whose lists may not
  // have caught up with a new file.
  const stream = useStreamMode();
  const hidden = stream.enabled || stream.hideEnabled;
  const source = cards.find((j) => j.files > 0) ?? null;
  const newest = useQuery<number | null>({
    queryKey: ["downloads-picture", source?.id ?? 0, source?.files ?? 0],
    enabled: source !== null && !hidden,
    staleTime: Infinity,
    // the last picture stays while the next is looked up
    placeholderData: keepPreviousData,
    queryFn: async () => {
      const r = await client.search({
        scope: "all",
        terms: [`system:job=${source!.id}`],
        file_domain: null,
        tag_domain: null,
        sort: "import_time",
        descending: true,
        seed: null,
        ids_only: true,
        offset: 0,
        limit: 1,
      });
      return r.ids[0] ?? null;
    },
  });
  const picture = source !== null && !hidden ? (newest.data ?? null) : null;
  // A thumbnail asked for the moment its file arrived may not be ready:
  // asked again a few times before the picture is given up.
  const [tries, setTries] = useState<{ id: number; n: number }>({ id: 0, n: 0 });
  const attempt = picture !== null && tries.id === picture ? tries.n : 0;
  const retry = useRef<number | null>(null);
  useEffect(() => () => void (retry.current !== null && window.clearTimeout(retry.current)), []);
  const failedPicture = () => {
    if (picture === null || attempt >= PICTURE_TRIES) return;
    const id = picture;
    retry.current = window.setTimeout(() => setTries({ id, n: attempt + 1 }), 1500);
  };
  const showPicture = picture !== null && attempt < PICTURE_TRIES;
  const pictureUrl = picture === null ? "" : client.thumbnailUrl(picture) + (attempt > 0 ? `${client.thumbnailUrl(picture).includes("?") ? "&" : "?"}again=${attempt}` : "");

  // Nothing running and nothing unacknowledged: the pill stays, and says so.
  const empty = cards.length === 0;
  const handled = running.reduce((n, j) => n + j.done + j.skipped + j.failed, 0);
  const total = running.reduce((n, j) => n + j.total, 0);
  const added = cards.reduce((n, j) => n + j.files, 0);
  const pct = total > 0 ? Math.min(100, Math.round((handled / total) * 100)) : 0;
  const failed = finished.filter((j) => j.state === "failed" || j.failed > 0).length;

  return (
    <div className="downloads" ref={wrap}>
      {open && !empty && (
        <section className="downloads-panel" role="dialog" aria-label="downloads">
          <div className="downloads-head">
            <strong>downloads</strong>
            <span className="muted">
              {running.length} running · {finished.length} finished
            </span>
            <span className="spacer" />
            {finished.length > 0 && (
              <button
                className="small"
                onClick={() => {
                  // up to the newest of them; one dismissed singly that ended later stays dismissed
                  const since = Math.max(ack.since, ...finished.map((j) => j.updated_ms));
                  acknowledge({ since, ids: ack.ids.filter((n) => jobs.data?.some((x) => x.id === n && x.updated_ms > since)) });
                  clearNotices(finished.map((j) => j.id));
                }}
                title="take the finished ones off this list, and their notices out of the bell's panel"
              >
                clear finished
              </button>
            )}
          </div>
          <div className="downloads-list">
            {cards.map((j) => (
              <JobToast
                key={j.id}
                job={j}
                onOpen={() => {
                  setOpen(false);
                  onOpenSearch({ terms: [`system:job=${j.id}`], fileDomain: "my files" }, j.name);
                }}
                onDismiss={() => {
                  acknowledge({ since: ack.since, ids: [...ack.ids.filter((n) => jobs.data?.some((x) => x.id === n)), j.id] });
                  clearNotices([j.id]);
                }}
              />
            ))}
          </div>
        </section>
      )}
      <button
        className={"downloads-pill" + (running.length > 0 ? " running" : "") + (showPicture ? " pictured" : "") + (open ? " open" : "") + (empty ? " idle" : "")}
        onClick={() => !empty && setOpen((o) => !o)}
        aria-expanded={open && !empty}
        title={empty ? "downloads show here while they run and until you have looked at them" : open ? "hide the downloads" : "show the downloads"}
      >
        {showPicture && <img className="downloads-picture" key={pictureUrl} src={pictureUrl} alt="" onError={failedPicture} />}
        {showPicture && <span className="downloads-shade" />}
        <span className="downloads-text">
          {empty ? (
            <span className="downloads-none">No new downloads yet</span>
          ) : running.length > 0 ? (
            <>
              <i className="downloads-dot" aria-hidden />
              <b>
                {running.length} {running.length === 1 ? "download" : "downloads"}
              </b>
              <span>
                {handled.toLocaleString()} of {total > 0 ? total.toLocaleString() : "?"}
              </span>
              {added > 0 && <span className="downloads-new">{added.toLocaleString()} new</span>}
            </>
          ) : (
            <>
              <b>downloads</b>
              <span>{finished.length} finished</span>
              {added > 0 && <span className="downloads-new">{added.toLocaleString()} new</span>}
              {failed > 0 && <span className="downloads-bad">{failed} with failures</span>}
            </>
          )}
        </span>
        {running.length > 0 && (
          <span className={"downloads-bar" + (total === 0 ? " indeterminate" : "")}>
            <i style={total === 0 ? undefined : { width: `${pct}%` }} />
          </span>
        )}
      </button>
    </div>
  );
}

const PICTURE_TRIES = 4;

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
