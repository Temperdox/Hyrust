import { useEffect, useMemo, useState, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import type { LibraryStats } from "../api/bindings/LibraryStats";
import type { LibraryActivity } from "../api/bindings/LibraryActivity";
import { useClient } from "../api/context";
import LineChart from "./LineChart";
import StatusPanel from "./StatusPanel";

const DAY_MS = 86_400_000;

/// Library statistics as a dashboard: big numbers, line charts of what
/// happened over time, and the breakdowns by type, domain and storage.
/// Everything is plain SVG and CSS; numbers come from /stats and
/// /stats/activity, which the event stream keeps fresh.
export default function StatsPage({ active }: { active: boolean }) {
  const client = useClient();
  const stats = useQuery({ queryKey: ["stats"], queryFn: () => client.stats(), refetchInterval: 120_000 });
  const activity = useQuery({
    queryKey: ["activity", 365],
    queryFn: () => client.activity(365),
    enabled: active,
    staleTime: 60_000,
  });
  const [range, setRange] = useState<30 | 90 | 365>(90);
  // The file-type slice under the pointer, shared by the donut and its legend.
  const [hot, setHot] = useState<number | null>(null);

  // Replay the entrance animations each time the page is shown.
  const [run, setRun] = useState(0);
  useEffect(() => {
    if (active) setRun((n) => n + 1);
  }, [active]);

  if (stats.isError) return <p className="error">could not load statistics: {(stats.error as Error).message}</p>;
  if (!stats.data) return <p className="muted stats-loading">loading statistics…</p>;
  const s = stats.data;
  const a = activity.data;
  const archived = s.archive;
  const forgotten = s.known_files - s.files;
  const groups = mimeGroups(s);
  const myFiles = s.domains.find((d) => d.service.name === "my files")?.files ?? s.files;
  const trash = s.domains.find((d) => d.service.kind === "Trash")?.files ?? 0;

  return (
    <div className="stats-page">
      <StatusPanel active={active} />
      <div className="stats-main" key={run}>
        <div className="stats-row">
          <BigNumber
            label="total imported"
            value={s.known_files}
            hue={0}
            sub={`${s.files.toLocaleString()} kept · ${trash.toLocaleString()} in trash${forgotten > 0 ? ` · ${forgotten.toLocaleString()} deleted` : ""}`}
          />
          <BigNumber label="in inbox" value={s.inbox} hue={1} sub={`${pct(s.inbox, s.files)} of kept files`} />
          <BigNumber label="archived" value={archived} hue={2} sub={`${pct(archived, s.files)} of kept files`} />
          <BigNumber label="tags" value={s.tags} hue={3} sub={`${s.mapping_events.toLocaleString()} mapping events`} />
          <BigNumber label="urls" value={s.urls} hue={4} sub={`${s.phashes.toLocaleString()} perceptual hashes`} />
          <div className="card big-number" style={{ animationDelay: "0.35s" }}>
            <span className="label">storage</span>
            <span className="number">{a ? bytes(a.bytes_total) : "…"}</span>
            <span className="sub">{a ? `largest file ${bytes(a.largest_file_bytes)}` : "measuring"}</span>
          </div>
        </div>

        <div className="stats-grid">
          <section className="card stats-card span-8">
            <div className="card-head">
              <h3>activity</h3>
              <div className="range">
                {([30, 90, 365] as const).map((d) => (
                  <button key={d} className={"chip" + (range === d ? " active" : "")} onClick={() => setRange(d)}>
                    {d === 365 ? "year" : `${d} days`}
                  </button>
                ))}
              </div>
            </div>
            {a ? <Activity a={a} range={range} /> : <p className="muted">{activity.isError ? "activity needs a newer daemon" : "loading…"}</p>}
          </section>

          <section className="card stats-card span-4">
            <h3>imports</h3>
            <Bars items={importWindows(a)} color={palette(1)} />
          </section>

          <section className="card stats-card span-6">
            <h3>library growth</h3>
            {a && a.growth.length > 0 ? (
              <LineChart
                series={[
                  { key: "size", label: "files in library", color: palette(0), values: a.growth.map((g) => g.cumulative) },
                  { key: "month", label: "imported per month", color: palette(2), values: a.growth.map((g) => g.imported), off: true },
                ]}
                fromMs={a.growth[0]!.month_ms}
                stepMs={monthStep(a)}
                monthly
                height={200}
              />
            ) : (
              <p className="muted">no imports yet</p>
            )}
          </section>

          <section className="card stats-card span-6">
            <h3>storage</h3>
            {a ? (
              <ul className="format-list stacked fade-list">
                {a.bytes_by_kind.map((k, i) => (
                  <li key={k.name} style={{ animationDelay: `${0.1 + i * 0.06}s` }}>
                    <span className="name">{k.name}</span>
                    <span className="track">
                      <span
                        className="fill"
                        style={{
                          width: `${(100 * k.bytes) / Math.max(1, a.bytes_total)}%`,
                          background: palette(i % 6),
                          animationDelay: `${0.2 + i * 0.06}s`,
                        }}
                      />
                    </span>
                    <span className="value">{bytes(k.bytes)}</span>
                    <span className="muted">{pct(k.bytes, a.bytes_total)}</span>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="muted">loading…</p>
            )}
            {a && (
              <p className="muted small">
                {a.bytes_by_kind.reduce((n, k) => n + k.files, 0).toLocaleString()} files, average {bytes(a.bytes_total / Math.max(1, s.files))}
              </p>
            )}
          </section>

          <section className="card stats-card span-4">
            <h3>file types</h3>
            <div className="donut-row">
              <Donut slices={groups.map((g, i) => ({ value: g.files, color: palette(i) }))} total={s.files} hot={hot} onHot={setHot} />
              <ul className="legend fade-list" onMouseLeave={() => setHot(null)}>
                {groups.map((g, i) => (
                  <li
                    key={g.name}
                    className={hot === null ? "" : hot === i ? "hot" : "dim"}
                    style={{ animationDelay: `${0.15 + i * 0.08}s` }}
                    onMouseEnter={() => setHot(i)}
                  >
                    <span className="swatch" style={{ background: palette(i) }} />
                    <span className="name">{g.name}</span>
                    <span className="value">{g.files.toLocaleString()}</span>
                    <span className="muted">{pct(g.files, s.files)}</span>
                  </li>
                ))}
              </ul>
            </div>
          </section>

          <section className="card stats-card span-4">
            <h3>inbox progress</h3>
            <div className="gauge-row">
              <Gauge value={archived} total={s.files} label="archived" />
              <div className="gauge-notes fade-list">
                <p style={{ animationDelay: "0.2s" }}>
                  <b>{archived.toLocaleString()}</b> files processed
                </p>
                <p style={{ animationDelay: "0.3s" }}>
                  <b>{s.inbox.toLocaleString()}</b> still waiting in the inbox
                </p>
                <p style={{ animationDelay: "0.4s" }} className="muted">
                  F7 archives the selection on any search page
                </p>
              </div>
            </div>
          </section>

          <section className="card stats-card span-4">
            <h3>file domains</h3>
            <Bars items={s.domains.map((d) => ({ label: d.service.name, value: d.files }))} color={palette(2)} max={myFiles} />
          </section>

          <section className="card stats-card span-6">
            <h3>formats</h3>
            <ul className="format-list columns fade-list">
              {s.mimes.slice(0, 12).map((m, i) => (
                <li key={m.mime} style={{ animationDelay: `${0.1 + i * 0.06}s` }}>
                  <span className="name">{m.name}</span>
                  <span className="track">
                    <span
                      className="fill"
                      style={{
                        width: `${(100 * m.files) / Math.max(1, s.files)}%`,
                        background: palette(i % 6),
                        animationDelay: `${0.2 + i * 0.06}s`,
                      }}
                    />
                  </span>
                  <span className="value" title={m.files.toLocaleString()}>
                    {compactCount(m.files)}
                  </span>
                  <span className="muted">{pct(m.files, s.files)}</span>
                </li>
              ))}
            </ul>
          </section>

          <section className="card stats-card span-6">
            <h3>collection</h3>
            <ul className="kv-list fade-list">
              {(
                [
                  ["files with urls", a ? a.files_with_urls.toLocaleString() : "…"],
                  ["files with notes", a ? a.files_with_notes.toLocaleString() : "…"],
                  ["ratings", a ? a.ratings.toLocaleString() : "…"],
                  ["duplicate groups", a ? a.duplicate_groups.toLocaleString() : "…"],
                  ["deletion records", a ? a.deletions.toLocaleString() : "…"],
                  ["subscriptions", a ? a.subscriptions.toLocaleString() : "…"],
                  ["jobs", a ? a.jobs.toLocaleString() : "…"],
                  ["pages", a ? a.pages.toLocaleString() : "…"],
                  ["first import", a?.oldest_import_ms ? date(a.oldest_import_ms) : "…"],
                  ["latest import", a?.newest_import_ms ? date(a.newest_import_ms) : "…"],
                  ["mapping log", `${s.mapping_events.toLocaleString()} events`],
                  ["perceptual hashes", `${s.phashes.toLocaleString()} (${pct(s.phashes, s.files)})`],
                  ["thumbnail codecs", s.thumbnail_codecs.join(", ")],
                ] as [string, string][]
              ).map(([k, v], i) => (
                <li key={k} style={{ animationDelay: `${0.08 + i * 0.05}s` }}>
                  <span>{k}</span>
                  <b>{v}</b>
                </li>
              ))}
            </ul>
          </section>
        </div>
      </div>
    </div>
  );
}

function Activity({ a, range }: { a: LibraryActivity; range: number }) {
  const n = Math.min(range, a.days);
  const start = a.days - n;
  const pick = (name: string) => a.daily.find((d) => d.name === name)?.values.slice(start) ?? [];
  return (
    <LineChart
      series={[
        { key: "imported", label: "imported", color: palette(0), values: pick("imported") },
        { key: "trashed", label: "trashed", color: palette(1), values: pick("trashed") },
        { key: "purged", label: "purged", color: palette(4), values: pick("purged") },
        { key: "tags", label: "tag changes", color: palette(2), values: pick("tag_events"), off: true },
      ]}
      fromMs={a.from_ms + start * a.bucket_ms}
      stepMs={a.bucket_ms}
      height={240}
    />
  );
}

function importWindows(a: LibraryActivity | undefined): { label: string; value: number; pending?: boolean }[] {
  const windows: [string, number][] = [
    ["today", 1],
    ["7 days", 7],
    ["30 days", 30],
    ["90 days", 90],
    ["1 year", 365],
  ];
  const imported = a?.daily.find((d) => d.name === "imported")?.values;
  return windows.map(([label, days]) => {
    if (!imported) return { label, value: 0, pending: true };
    const slice = imported.slice(Math.max(0, imported.length - days));
    return { label, value: slice.reduce((x, y) => x + y, 0) };
  });
}

/** Average month length over the growth range, so the x axis spaces evenly. */
function monthStep(a: LibraryActivity): number {
  const g = a.growth;
  if (g.length < 2) return 30 * DAY_MS;
  return (g[g.length - 1]!.month_ms - g[0]!.month_ms) / (g.length - 1);
}

function pct(n: number, total: number): string {
  if (!total) return "0%";
  const p = (100 * n) / total;
  return (p >= 10 ? p.toFixed(0) : p.toFixed(1)) + "%";
}

function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

function date(ms: number): string {
  return new Date(ms).toLocaleDateString();
}

const PALETTE = ["var(--accent)", "var(--accent-2)", "#4cc9f0", "#b5e48c", "#f9c74f", "#c77dff"];
function palette(i: number): string {
  return PALETTE[i % PALETTE.length]!;
}

function mimeGroups(s: LibraryStats): { name: string; files: number }[] {
  const g: Record<string, number> = {};
  for (const m of s.mimes) {
    const name = m.mime.startsWith("video/")
      ? "video"
      : m.name.startsWith("animated") || m.mime === "image/apng"
        ? "animation"
        : m.mime.startsWith("image/")
          ? "image"
          : m.mime.startsWith("audio/")
            ? "audio"
            : "other";
    g[name] = (g[name] ?? 0) + m.files;
  }
  return Object.entries(g)
    .map(([name, files]) => ({ name, files }))
    .sort((a, b) => b.files - a.files);
}

function BigNumber({ label, value, sub, hue }: { label: string; value: number; sub: string; hue: number }) {
  return (
    <div className="card big-number" style={{ animationDelay: `${hue * 0.07}s` }}>
      <span className="label">{label}</span>
      <CountUp value={value} />
      <span className="sub">{sub}</span>
    </div>
  );
}

/// Counts to the value from what it shows now: from zero when the page
/// opens, and from the number on screen when it changes (a download adding
/// files while the page is open), quicker for a small step.
function CountUp({ value }: { value: number }) {
  const [shown, setShown] = useState(0);
  const at = useRef(0);
  useEffect(() => {
    let frame = 0;
    const from = at.current;
    if (from === value) return;
    const start = performance.now();
    const dur = from === 0 ? 1100 : 450;
    const tick = (t: number) => {
      const k = Math.min(1, (t - start) / dur);
      const eased = 1 - Math.pow(1 - k, 3);
      at.current = Math.round(from + (value - from) * eased);
      setShown(at.current);
      if (k < 1) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [value]);
  return <span className="number">{shown.toLocaleString()}</span>;
}

function Donut({
  slices,
  total,
  hot,
  onHot,
}: {
  slices: { value: number; color: string }[];
  total: number;
  hot: number | null;
  onHot: (i: number | null) => void;
}) {
  const r = 54;
  const c = 2 * Math.PI * r;
  let offset = 0;
  const arcs = slices.map((s, i) => {
    const frac = total ? s.value / total : 0;
    const arc = { ...s, frac, start: offset, i };
    offset += frac;
    return arc;
  });
  return (
    <svg className="donut" viewBox="0 0 140 140" width="160" height="160" onMouseLeave={() => onHot(null)}>
      <circle cx="70" cy="70" r={r} fill="none" stroke="var(--card-soft)" strokeWidth="18" />
      {arcs.map((a) => (
        <circle
          key={a.i}
          cx="70"
          cy="70"
          r={r}
          fill="none"
          stroke={a.color}
          strokeWidth="18"
          strokeLinecap="butt"
          strokeDasharray={`${a.frac * c} ${c}`}
          strokeDashoffset={-a.start * c}
          transform="rotate(-90 70 70)"
          className={"donut-arc" + (hot === null ? "" : hot === a.i ? " hot" : " dim")}
          style={{ animationDelay: `${0.1 + a.i * 0.12}s` }}
          onMouseEnter={() => onHot(a.i)}
        />
      ))}
      <text x="70" y="66" textAnchor="middle" className="donut-big">
        {slices.length}
      </text>
      <text x="70" y="84" textAnchor="middle" className="donut-small">
        kinds
      </text>
    </svg>
  );
}

function Gauge({ value, total, label }: { value: number; total: number; label: string }) {
  const r = 54;
  const c = 2 * Math.PI * r;
  const frac = total ? value / total : 0;
  const sweep = 0.75; // three quarters of a circle, opening at the bottom
  return (
    <svg className="gauge" viewBox="0 0 140 140" width="160" height="160">
      <circle
        cx="70"
        cy="70"
        r={r}
        fill="none"
        stroke="var(--card-soft)"
        strokeWidth="14"
        strokeLinecap="round"
        strokeDasharray={`${sweep * c} ${c}`}
        transform="rotate(135 70 70)"
      />
      <circle
        cx="70"
        cy="70"
        r={r}
        fill="none"
        stroke="url(#gauge-grad)"
        strokeWidth="14"
        strokeLinecap="round"
        strokeDasharray={`${frac * sweep * c} ${c}`}
        transform="rotate(135 70 70)"
        className="gauge-arc"
      />
      <defs>
        <linearGradient id="gauge-grad" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="var(--accent-2)" />
          <stop offset="1" stopColor="var(--accent)" />
        </linearGradient>
      </defs>
      <text x="70" y="72" textAnchor="middle" className="donut-big">
        {pct(value, total)}
      </text>
      <text x="70" y="90" textAnchor="middle" className="donut-small">
        {label}
      </text>
    </svg>
  );
}

function Bars({ items, color, max }: { items: { label: string; value: number; pending?: boolean }[]; color: string; max?: number }) {
  const top = useMemo(() => Math.max(1, max ?? Math.max(...items.map((i) => i.value))), [items, max]);
  return (
    <div className="bars">
      {items.map((it, i) => (
        <div className="bar-col" key={it.label}>
          <span className="bar-value">{it.pending ? "…" : it.value.toLocaleString()}</span>
          <div className="bar-track">
            <div
              className="bar-fill"
              style={{
                height: `${Math.max(2, (100 * it.value) / top)}%`,
                background: color,
                animationDelay: `${0.1 + i * 0.08}s`,
              }}
            />
          </div>
          <span className="bar-label">{it.label}</span>
        </div>
      ))}
    </div>
  );
}

/// A count in at most four characters: 359, 1.1K, 39K, 359K, 1.2M, 12M.
function compactCount(n: number): string {
  if (n < 1000) return String(n);
  if (n < 10_000) return `${(n / 1000).toFixed(1)}K`;
  if (n < 1_000_000) return `${Math.round(n / 1000)}K`;
  if (n < 10_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  return `${Math.round(n / 1_000_000)}M`;
}
