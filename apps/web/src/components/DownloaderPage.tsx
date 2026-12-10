import { pressable } from "./a11y";
import Select from "./Select";
import RouteSelect from "./RouteSelect";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { ImportStatus } from "../api/bindings/ImportStatus";
import type { JobInfo } from "../api/bindings/JobInfo";
import type { JobItemStatus } from "../api/bindings/JobItemStatus";
import type { JobKind } from "../api/bindings/JobKind";
import type { JobState } from "../api/bindings/JobState";
import { useClient } from "../api/context";
import Segmented from "./Segmented";
import { formatSize } from "./tags";

/// The downloader page: one page type, the source is a setting. Local files
/// upload straight from the browser; URLs and server paths become jobs the
/// daemon runs in the background and that survive a closed tab.
type Source = "files" | "urls" | "paths" | "gallery" | "watcher";

interface Upload {
  key: number;
  name: string;
  size: number;
  state: "queued" | "uploading" | "done" | "failed";
  status?: ImportStatus;
  id?: number;
  error?: string;
}

const FINAL: JobState[] = ["done", "failed", "cancelled"];
const isFinal = (s: JobState) => FINAL.includes(s);

export default function DownloaderPage({
  active,
  onStatus,
  onLibraryChanged,
}: {
  active: boolean;
  onStatus: (s: string) => void;
  onLibraryChanged: () => void;
}) {
  const client = useClient();
  const qc = useQueryClient();
  const [source, setSource] = useState<Source>("urls");
  const [tags, setTags] = useState("");
  const [archived, setArchived] = useState(false);
  const [allowDeleted, setAllowDeleted] = useState(false);
  const [route, setRoute] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [text, setText] = useState("");
  const [selected, setSelected] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [gug, setGug] = useState("");
  const [query, setQuery] = useState("");
  const [fileLimit, setFileLimit] = useState(0);
  const [hydrusJson, setHydrusJson] = useState("");
  const [importNote, setImportNote] = useState<string | null>(null);

  const downloaders = useQuery({
    queryKey: ["downloaders"],
    queryFn: () => client.downloaders(),
    enabled: active,
    staleTime: 60_000,
  });
  useEffect(() => {
    if (!gug && downloaders.data?.gugs.length) {
      const first = downloaders.data.gugs.find((g) => g.functional) ?? downloaders.data.gugs[0]!;
      setGug(first.name);
    }
  }, [downloaders.data, gug]);
  const selectedGug = downloaders.data?.gugs.find((g) => g.name === gug) ?? null;

  const importHydrus = useMutation({
    mutationFn: (json: string) => client.importDownloaders(json),
    onSuccess: (r) => {
      setImportNote(
        `imported ${r.imported} object${r.imported === 1 ? "" : "s"}; ${r.downloaders.url_classes} url classes, ${r.downloaders.parsers} parsers, ${r.downloaders.gugs.length} gallery generators`,
      );
      setHydrusJson("");
      void qc.invalidateQueries({ queryKey: ["downloaders"] });
    },
    onError: (e) => setImportNote((e as Error).message),
  });

  const tagList = useMemo(
    () =>
      tags
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean),
    [tags],
  );

  // Jobs, polled while any is active.
  const jobs = useQuery({
    queryKey: ["jobs"],
    queryFn: () => client.jobs(),
    enabled: active,
    // Events drive updates; this is a fallback for a lost stream.
    refetchInterval: (q) => (q.state.data?.some((j) => !isFinal(j.state)) ? 5000 : 60_000),
  });
  const selectedJob = jobs.data?.find((j) => j.id === selected) ?? null;
  useEffect(() => {
    if (selected === null && jobs.data?.length) setSelected(jobs.data[0]!.id);
  }, [jobs.data, selected]);

  const create = useMutation({
    mutationFn: (body: { kind: JobKind; urls?: string[]; paths?: string[]; gug?: string; query?: string }) =>
      client.createJob({
        kind: body.kind,
        name: name.trim() || null,
        urls: body.urls ?? [],
        paths: body.paths ?? [],
        tags: tagList,
        tag_service: null,
        archived,
        allow_deleted: allowDeleted,
        gug: body.gug ?? null,
        query: body.query ?? null,
        file_limit: body.kind === "gallery" ? fileLimit : 0,
        parsed_tag_service: null,
        subscription: null,
        query_index: null,
        route,
        seen_files: [],
        seen_title: null,
        find_original: null,
        seen_site: null,
      }),
    onSuccess: (job) => {
      setText("");
      setError(null);
      setSelected(job.id);
      void qc.invalidateQueries({ queryKey: ["jobs"] });
    },
    onError: (e) => setError((e as Error).message),
  });

  const control = useMutation({
    mutationFn: async ({ id, action }: { id: number; action: "pause" | "resume" | "cancel" | "delete" }) => {
      if (action === "delete") await client.deleteJob(id);
      else await client.jobAction(id, action);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["jobs"] });
      onLibraryChanged();
    },
    onError: (e) => setError((e as Error).message),
  });

  // Browser uploads (source = files), kept in the page.
  const [uploads, setUploads] = useState<Upload[]>([]);
  const queue = useRef<{ key: number; file: File }[]>([]);
  const nextUploadKey = useRef(1);
  const running = useRef(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const [dragging, setDragging] = useState(false);
  const pump = useCallback(async () => {
    if (running.current) return;
    running.current = true;
    while (queue.current.length) {
      const item = queue.current.shift()!;
      setUploads((it) => it.map((x) => (x.key === item.key ? { ...x, state: "uploading" } : x)));
      try {
        const res = await client.upload(item.file, tagList, archived);
        setUploads((it) =>
          it.map((x) =>
            x.key === item.key ? { ...x, state: "done", status: res.result.status, id: res.result.id } : x,
          ),
        );
      } catch (e) {
        setUploads((it) =>
          it.map((x) => (x.key === item.key ? { ...x, state: "failed", error: (e as Error).message } : x)),
        );
      }
    }
    running.current = false;
    onLibraryChanged();
  }, [client, tagList, archived, onLibraryChanged]);
  const enqueue = useCallback(
    (files: FileList | File[]) => {
      const list = Array.from(files);
      if (!list.length) return;
      const items = list.map((file) => ({ key: nextUploadKey.current++, file }));
      setUploads((it) => [
        ...it,
        ...items.map(({ key, file }) => ({ key, name: file.name, size: file.size, state: "queued" as const })),
      ]);
      queue.current.push(...items);
      void pump();
    },
    [pump],
  );

  useEffect(() => {
    if (!active) return;
    const running = jobs.data?.filter((j) => j.state === "running").length ?? 0;
    const queued = jobs.data?.filter((j) => j.state === "queued").length ?? 0;
    onStatus(`downloader: ${running} running, ${queued} queued`);
  }, [active, jobs.data, onStatus]);

  const lines = text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);

  return (
    <div
      className={"downloader-page" + (dragging ? " dragging" : "")}
      onDragOver={(e) => {
        if (source !== "files") return;
        e.preventDefault();
        setDragging(true);
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={(e) => {
        if (source !== "files") return;
        e.preventDefault();
        setDragging(false);
        enqueue(e.dataTransfer.files);
      }}
    >
      <aside className="dl-sidebar">
        <section className="card dl-new">
          <h3>new import</h3>
          <Segmented
            label="source"
            value={source}
            onChange={setSource}
            options={[
              { value: "files", label: "local files" },
              { value: "urls", label: "file urls" },
              { value: "paths", label: "server paths" },
              { value: "gallery", label: "gallery" },
              { value: "watcher", label: "watcher" },
            ]}
          />
          <label>
            tags for every file (comma separated)
            <input value={tags} onChange={(e) => setTags(e.target.value)} placeholder="source:phone, creator:me" />
          </label>
          <div className="dl-options">
            <label className="inline">
              <input type="checkbox" checked={archived} onChange={(e) => setArchived(e.target.checked)} /> skip the inbox
            </label>
            <label className="inline">
              <input type="checkbox" checked={allowDeleted} onChange={(e) => setAllowDeleted(e.target.checked)} /> re-import previously deleted
            </label>
          </div>
          <label>
            network route
            <RouteSelect value={route} onChange={setRoute} />
          </label>

          {source === "files" && (
            <>
              <div className="dropzone" onClick={() => fileInput.current?.click()} {...pressable(() => fileInput.current?.click())}>
                {dragging ? "drop to import" : "drag files here, or click to choose"}
              </div>
              <input ref={fileInput} type="file" multiple hidden onChange={(e) => e.target.files && enqueue(e.target.files)} />
              {uploads.length > 0 && (
                <ul className="upload-list">
                  {uploads.map((u) => (
                    <li key={u.key} className={u.state}>
                      <span className="name">{u.name}</span>
                      <span className="muted">{formatSize(u.size)}</span>
                      <span>{u.state === "done" ? (u.status ?? "").replace("_", " ") : u.state}</span>
                    </li>
                  ))}
                </ul>
              )}
            </>
          )}

          {(source === "urls" || source === "paths") && (
            <>
              <label>
                job name (optional)
                <input value={name} onChange={(e) => setName(e.target.value)} placeholder={source === "urls" ? "urls from e926.net" : "paths"} />
              </label>
              <label>
                {source === "urls" ? "direct file urls, one per line" : "paths on the server, one per line (folders are recursed)"}
                <textarea
                  value={text}
                  onChange={(e) => setText(e.target.value)}
                  rows={8}
                  placeholder={source === "urls" ? "https://static1.e926.net/data/…/abc.png" : "/path/to/incoming"}
                  spellCheck={false}
                />
              </label>
              <button
                className="primary"
                disabled={lines.length === 0 || create.isPending}
                onClick={() =>
                  create.mutate(source === "urls" ? { kind: "import_urls", urls: lines } : { kind: "import_paths", paths: lines })
                }
              >
                queue {lines.length ? `${lines.length} ${source === "urls" ? "url" : "path"}${lines.length === 1 ? "" : "s"}` : source}
              </button>
              {source === "urls" && (
                <p className="muted small-note">
                  File urls download directly. Post urls and gallery urls from known sites (e621, e926, e6ai built in, plus
                  anything imported from Hydrus) are fetched and parsed for the file, tags, sources and notes.
                </p>
              )}
            </>
          )}

          {source === "gallery" && (
            <>
              <label>
                downloader
                <Select value={gug} onChange={(e) => setGug(e.target.value)}>
                  {(downloaders.data?.gugs ?? []).map((g) => (
                    <option key={g.key} value={g.name} disabled={!g.functional}>
                      {g.name}
                      {g.functional ? "" : " (no parser)"}
                    </option>
                  ))}
                </Select>
              </label>
              <label>
                {selectedGug?.initial_search_text ?? "search query"}
                <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder={selectedGug?.example_search_text ?? ""} />
              </label>
              <div className="dl-options">
                <label>
                  file limit (0 = everything)
                  <input
                    type="number"
                    min={0}
                    value={fileLimit}
                    onChange={(e) => setFileLimit(Math.max(0, Number(e.target.value) || 0))}
                  />
                </label>
                <label>
                  job name (optional)
                  <input value={name} onChange={(e) => setName(e.target.value)} placeholder={gug && query ? `${gug}: ${query}` : ""} />
                </label>
              </div>
              <button
                className="primary"
                disabled={!gug || !query.trim() || create.isPending}
                onClick={() => create.mutate({ kind: "gallery", gug, query: query.trim() })}
              >
                search and download
              </button>
              {selectedGug && (
                <p className="muted small-note">
                  First page: <span className="mono">{selectedGug.example_url}</span>
                </p>
              )}
              <details className="dl-import">
                <summary>import Hydrus downloaders</summary>
                <p className="muted small-note">
                  Paste the JSON of Hydrus url classes, parsers or gallery url generators (an object, a list, or a whole network
                  domain manager dump). They are kept and loaded on every start.
                </p>
                <textarea
                  value={hydrusJson}
                  onChange={(e) => setHydrusJson(e.target.value)}
                  rows={4}
                  spellCheck={false}
                  placeholder="[50, &quot;my url class&quot;, 15, [...]]"
                />
                <button className="small" disabled={!hydrusJson.trim() || importHydrus.isPending} onClick={() => importHydrus.mutate(hydrusJson)}>
                  import
                </button>
                {importNote && <p className="muted small-note">{importNote}</p>}
              </details>
            </>
          )}

          {source === "watcher" && (
            <p className="muted small-note">Thread watchers arrive with subscriptions. Until then, use gallery searches or urls.</p>
          )}
          {error && <p className="error">{error}</p>}
        </section>
      </aside>

      <div className="dl-main">
        <section className="card jobs-card">
          <h3>jobs</h3>
          <div className="jobs-list">
            {(jobs.data ?? []).map((j) => (
              <JobRow
                key={j.id}
                job={j}
                selected={j.id === selected}
                onSelect={() => setSelected(j.id)}
                onAction={(action) => control.mutate({ id: j.id, action })}
              />
            ))}
            {jobs.data && jobs.data.length === 0 && <p className="muted">no jobs yet</p>}
          </div>
        </section>
        {selectedJob && <JobDetail job={selectedJob} />}
      </div>
    </div>
  );
}

function JobRow({
  job: j,
  selected,
  onSelect,
  onAction,
}: {
  job: JobInfo;
  selected: boolean;
  onSelect: () => void;
  onAction: (a: "pause" | "resume" | "cancel" | "delete") => void;
}) {
  const finished = j.done + j.skipped + j.failed;
  const pct = j.total ? (100 * finished) / j.total : 0;
  return (
    <div className={"job-row" + (selected ? " selected" : "")} onClick={onSelect} {...pressable(onSelect)} aria-pressed={selected}>
      <div className="job-head">
        <span className={"state-badge " + j.state}>{j.state}</span>
        <span className="job-name">
          #{j.id} {j.name}
        </span>
        <span className="muted job-kind">{j.kind.replace("_", " ")}</span>
        <span className="spacer" />
        <span className="job-counts">
          {finished.toLocaleString()} / {j.total.toLocaleString()}
          {j.skipped ? ` · ${j.skipped} skipped` : ""}
          {j.failed ? ` · ${j.failed} failed` : ""}
        </span>
        <span className="job-actions" role="presentation" onClick={(e) => e.stopPropagation()}>
          {(j.state === "running" || j.state === "queued") && (
            <button className="small" onClick={() => onAction("pause")}>
              pause
            </button>
          )}
          {(j.state === "paused" || j.state === "failed") && (
            <button className="small" onClick={() => onAction("resume")}>
              resume
            </button>
          )}
          {!isFinal(j.state) && (
            <button className="small danger" onClick={() => onAction("cancel")}>
              cancel
            </button>
          )}
          {isFinal(j.state) && (
            <button className="small" onClick={() => onAction("delete")} title="remove this job and its history">
              remove
            </button>
          )}
        </span>
      </div>
      <div className="job-bar">
        <span className={"job-fill " + j.state} style={{ width: `${pct}%` }} />
      </div>
      {j.error && <div className="error">{j.error}</div>}
    </div>
  );
}

function JobDetail({ job }: { job: JobInfo }) {
  const client = useClient();
  const [filter, setFilter] = useState<JobItemStatus | "all">("all");
  const live = !isFinal(job.state);
  const items = useQuery({
    queryKey: ["job-items", job.id, filter, job.updated_ms],
    queryFn: () => client.jobItems(job.id, 0, 5000, filter === "all" ? null : filter),
    placeholderData: (prev) => prev,
    refetchInterval: live ? 5000 : false,
  });
  const log = useQuery({
    queryKey: ["job-log", job.id, job.updated_ms],
    queryFn: () => client.jobLog(job.id, 0, 500),
    placeholderData: (prev) => prev,
    refetchInterval: live ? 5000 : false,
  });
  const rows = items.data?.items ?? [];
  const listRef = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => listRef.current,
    estimateSize: () => 28,
    overscan: 10,
  });

  return (
    <section className="card job-detail">
      <div className="job-detail-head">
        <h3>
          #{job.id} {job.name}
        </h3>
        <Segmented
          label="item filter"
          value={filter}
          onChange={setFilter}
          options={[
            { value: "all", label: `all ${job.total}` },
            { value: "done", label: `done ${job.done}` },
            { value: "skipped", label: `skipped ${job.skipped}` },
            { value: "failed", label: `failed ${job.failed}` },
          ]}
        />
      </div>
      <div className="job-items" ref={listRef}>
        <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
          {virtualizer.getVirtualItems().map((v) => {
            const it = rows[v.index]!;
            return (
              <div
                key={it.index}
                className={"job-item " + it.status}
                style={{ position: "absolute", top: 0, left: 0, right: 0, height: 28, transform: `translateY(${v.start}px)` }}
              >
                <span className={"state-dot " + it.status} title={it.status} />
                <span className="source" title={it.source}>
                  {it.source}
                </span>
                <span className="note" title={it.note}>
                  {it.note}
                </span>
                {it.file_id != null && (
                  <a className="file-link" href={client.contentUrl(it.file_id)} target="_blank" rel="noreferrer">
                    #{it.file_id}
                  </a>
                )}
              </div>
            );
          })}
        </div>
        {rows.length === 0 && <p className="muted">no items</p>}
      </div>
      <div className="job-log">
        {(log.data ?? []).map((l) => (
          <div key={l.seq} className={"log-line " + l.level}>
            <span className="muted">{new Date(l.time_ms).toLocaleTimeString()}</span> {l.text}
          </div>
        ))}
      </div>
    </section>
  );
}
