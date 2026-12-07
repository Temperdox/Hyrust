import { pressable } from "./a11y";
import { useDifferences } from "./imageDiff";
import Select from "./Select";
import { useCallback, useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { DuplicateDecision } from "../api/bindings/DuplicateDecision";
import type { FileSummary } from "../api/bindings/FileSummary";
import type { PotentialPairInfo } from "../api/bindings/PotentialPairInfo";
import type { TagOrigins } from "../api/bindings/TagOrigins";
import type { FileDetail } from "../api/bindings/FileDetail";
import type { BatchPolicy } from "../api/bindings/BatchPolicy";
import type { BatchResult } from "../api/bindings/BatchResult";
import type { MergeTags } from "../api/bindings/MergeTags";
import type { VerdictWeights } from "../api/bindings/VerdictWeights";
import { useClient } from "../api/context";
import { useBlurred, useHidden } from "../state/streamMode";
import ConfirmDialog from "./ConfirmDialog";
import { formatSize, namespaceClass } from "./tags";

const DISTANCES = [0, 2, 4, 6, 8];

const DEFAULT_WEIGHTS: VerdictWeights = { resolution: 5, manual_tags: 3, organic_tags: 2, size: 2, ai_tags: 1, older: 1 };

/// The rules a batch run follows; the same weights colour the manual
/// verdict and the same merge choice applies to the buttons.
const DEFAULT_POLICY: BatchPolicy = {
  weights: DEFAULT_WEIGHTS,
  min_confidence: 0.5,
  min_distance: 0,
  max_distance: 0,
  merge_tags: "all",
  merge_urls: true,
  delete_other: true,
  limit: 500,
  dry_run: false,
};

const POLICY_KEY = "hyrust.dupes.policy";

function loadPolicy(): BatchPolicy {
  try {
    const raw = localStorage.getItem(POLICY_KEY);
    if (!raw) return DEFAULT_POLICY;
    const p = JSON.parse(raw) as Partial<BatchPolicy>;
    return { ...DEFAULT_POLICY, ...p, weights: { ...DEFAULT_WEIGHTS, ...(p.weights ?? {}) }, dry_run: false };
  } catch {
    return DEFAULT_POLICY;
  }
}

const CONFIDENCE: { value: number; label: string; hint: string }[] = [
  { value: 0.01, label: "any lead", hint: "whichever side wins more weight, however narrowly" },
  { value: 0.25, label: "probable", hint: "the winner leads by a quarter of the weight in play" },
  { value: 0.5, label: "clear", hint: "the winner leads by half the weight in play" },
  { value: 0.75, label: "overwhelming", hint: "the winner takes nearly every factor" },
];

const MERGE_TAGS: { value: MergeTags; label: string }[] = [
  { value: "all", label: "all tags" },
  { value: "non_ai", label: "all but AI tags" },
  { value: "none", label: "no tags" },
];

/// What tells copies apart. A side wins a factor outright; the weights (0
/// leaves a factor out) sum to the verdict. Mirrors the daemon's scoring.
/// `margin` is the share a side must lead by to win the factor (so a copy
/// a few bytes larger or a pixel wider is a tie); mirrors the daemon.
const FACTORS: { key: keyof VerdictWeights; label: string; hint: string; margin: number; value: (p: PotentialPairInfo, side: "a" | "b") => number }[] = [
  { key: "resolution", label: "resolution", hint: "at least 1% more pixels", margin: 0.01, value: (p, s) => (p[s].width ?? 0) * (p[s].height ?? 0) },
  { key: "manual_tags", label: "tags by hand", hint: "more tags someone typed", margin: 0, value: (p, s) => Number(p[`${s}_origins`].manual) },
  { key: "organic_tags", label: "downloader tags", hint: "more tags a downloader parsed", margin: 0, value: (p, s) => Number(p[`${s}_origins`].organic) },
  { key: "size", label: "file size", hint: "at least 5% more bytes", margin: 0.05, value: (p, s) => Number(p[s].size) },
  { key: "ai_tags", label: "AI tags", hint: "more tags an AI applied", margin: 0, value: (p, s) => Number(p[`${s}_origins`].ai) },
  { key: "older", label: "older import", hint: "imported first", margin: 0, value: (p, s) => -Number(p[s].import_time_ms) },
];

function verdict(p: PotentialPairInfo, w: VerdictWeights) {
  let a = 0;
  let b = 0;
  let total = 0;
  const forA: string[] = [];
  const forB: string[] = [];
  for (const f of FACTORS) {
    const weight = w[f.key];
    if (weight <= 0) continue;
    total += weight;
    const va = f.value(p, "a");
    const vb = f.value(p, "b");
    const beats = (x: number, y: number) => x > y * (1 + f.margin);
    const reason = (x: number, y: number) => (f.margin > 0 && y > 0 ? `${f.label} +${Math.min(999, Math.round(((x - y) / y) * 100))}%` : f.label);
    if (beats(va, vb)) {
      a += weight;
      forA.push(reason(va, vb));
    } else if (beats(vb, va)) {
      b += weight;
      forB.push(reason(vb, va));
    }
  }
  const lean = a === b || total === 0 ? null : a > b ? "a" : "b";
  const confidence = total === 0 ? 0 : Math.abs(a - b) / total;
  return { lean, confidence, a, b, forA, forB };
}

/// The duplicate filter: one potential pair at a time, side by side, with
/// the facts that tell copies apart and one key per decision.
export default function DuplicatesPage({ active, onStatus }: { active: boolean; onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const stats = useQuery({ queryKey: ["duplicates", "stats"], queryFn: () => client.duplicateStats(), enabled: active });
  const pairs = useQuery({ queryKey: ["duplicates", "pairs"], queryFn: () => client.duplicatePairs(0, 20), enabled: active });
  const [skipped, setSkipped] = useState<Set<string>>(() => new Set());
  const [distance, setDistance] = useState(4);
  const [error, setError] = useState<string | null>(null);
  const [compare, setCompare] = useState(false);
  // Mark in red where the two pictures differ (kept between visits).
  const [diff, setDiff] = useState<boolean>(() => localStorage.getItem("hyrust.dupes.diff") === "1");
  const toggleDiff = useCallback(() => {
    setDiff((v) => {
      localStorage.setItem("hyrust.dupes.diff", v ? "0" : "1");
      return !v;
    });
  }, []);
  // Whether a "better" decision carries the other copy's tags and urls over.
  const [merge, setMerge] = useState<boolean>(() => {
    try {
      return localStorage.getItem("hyrust.dupes.merge") !== "off";
    } catch {
      return true;
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem("hyrust.dupes.merge", merge ? "on" : "off");
    } catch {
      // storage unavailable; the choice just does not persist
    }
  }, [merge]);
  const [policy, setPolicy] = useState<BatchPolicy>(loadPolicy);
  useEffect(() => {
    try {
      localStorage.setItem(POLICY_KEY, JSON.stringify(policy));
    } catch {
      // storage unavailable; the choice just does not persist
    }
  }, [policy]);
  const hiddenFile = useHidden(client);
  const list = (pairs.data?.pairs ?? []).filter((p) => !skipped.has(`${p.a.id}-${p.b.id}`) && !hiddenFile(p.a.id) && !hiddenFile(p.b.id));
  const pair = list[0] ?? null;
  // One zoom and pan for both pictures, so the same spot of each is always
  // side by side. A new pair starts fitted.
  const [view, setView] = useState<PairView>(FITTED);
  const pairKey = pair ? `${pair.a.id}:${pair.b.id}` : "";
  useEffect(() => setView(FITTED), [pairKey]);

  useEffect(() => {
    // A skipped pair is still undecided in the library, so the library's
    // count keeps it; here it is taken off and named, so that skipping is
    // seen to do something.
    const left = Math.max(0, (stats.data?.pending_pairs ?? 0) - skipped.size);
    if (active) onStatus(`duplicates: ${left.toLocaleString()} pairs waiting${skipped.size ? `, ${skipped.size.toLocaleString()} skipped for now` : ""}`);
  }, [active, stats.data, skipped, onStatus]);

  const invalidate = () => {
    void qc.invalidateQueries({ queryKey: ["duplicates"] });
    void qc.invalidateQueries({ queryKey: ["search"] });
    void qc.invalidateQueries({ queryKey: ["stats"] });
  };
  const decide = useMutation({
    mutationFn: (body: { a: number; b: number; decision: DuplicateDecision; king?: number; delete_other?: boolean }) =>
      client.decideDuplicate({
        a: body.a,
        b: body.b,
        decision: body.decision,
        king: body.king ?? null,
        merge_content: merge,
        merge_tags: merge ? policy.merge_tags : "none",
        merge_urls: merge && policy.merge_urls,
        delete_other: body.delete_other ?? false,
      }),
    onSuccess: () => {
      setError(null);
      invalidate();
    },
    onError: (e) => setError((e as Error).message),
  });
  const search = useMutation({
    mutationFn: () => client.searchDuplicates(distance),
    onSuccess: (r) => {
      setError(null);
      onStatus(`duplicate search: ${r.candidates} candidates, ${r.added} new pairs, ${(r.elapsed_us / 1000).toFixed(0)} ms`);
      invalidate();
    },
    onError: (e) => setError((e as Error).message),
  });

  const act = useCallback(
    (what: "a-better" | "b-better" | "same" | "alternates" | "unrelated" | "skip") => {
      if (!pair || decide.isPending) return;
      const { a, b } = pair;
      switch (what) {
        case "a-better":
          decide.mutate({ a: a.id, b: b.id, decision: "same", king: a.id, delete_other: true });
          break;
        case "b-better":
          decide.mutate({ a: a.id, b: b.id, decision: "same", king: b.id, delete_other: true });
          break;
        case "same":
          decide.mutate({ a: a.id, b: b.id, decision: "same", king: a.id });
          break;
        case "alternates":
          decide.mutate({ a: a.id, b: b.id, decision: "alternates" });
          break;
        case "unrelated":
          decide.mutate({ a: a.id, b: b.id, decision: "false_positive" });
          break;
        case "skip":
          setSkipped((s) => new Set(s).add(`${a.id}-${b.id}`));
          break;
      }
    },
    [pair, decide],
  );

  useEffect(() => {
    if (!active) return;
    function onKey(e: KeyboardEvent) {
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      const map: Record<string, Parameters<typeof act>[0]> = {
        "1": "a-better",
        "2": "b-better",
        "3": "same",
        "4": "alternates",
        "5": "unrelated",
        " ": "skip",
        ArrowRight: "skip",
      };
      if (e.key === "d" || e.key === "D") {
        e.preventDefault();
        toggleDiff();
        return;
      }
      const what = map[e.key];
      if (what) {
        e.preventDefault();
        act(what);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, act, toggleDiff]);

  const bothImages = !!pair && pair.a.mime.startsWith("image/") && pair.b.mime.startsWith("image/");
  const differences = useDifferences(diff && bothImages && active, pair ? client.contentUrl(pair.a.id) : null, pair ? client.contentUrl(pair.b.id) : null);
  const diffNote = !diff
    ? "show differences"
    : !bothImages
      ? "differences: pictures only"
      : differences.error
        ? "differences: " + differences.error
        : !differences.found
          ? "looking for differences…"
          : differences.found.share < 0.0005
            ? "no visible difference"
            : `${(differences.found.share * 100).toFixed(differences.found.share < 0.1 ? 1 : 0)}% differs · red is on the picture with more there`;
  const s = stats.data;
  return (
    <div className="dupes-page">
      <aside className="dupes-side">
        <section className="card dupes-stats">
          <h3>duplicates</h3>
          <dl>
            <dt>pairs waiting</dt>
            <dd>{Math.max(0, (s?.pending_pairs ?? 0) - skipped.size).toLocaleString()}</dd>
            {skipped.size > 0 && (
              <>
                <dt title="still undecided: they come back the next time the page is opened">skipped for now</dt>
                <dd>{skipped.size.toLocaleString()}</dd>
              </>
            )}
            <dt>duplicate groups</dt>
            <dd>{(s?.duplicate_groups ?? 0).toLocaleString()}</dd>
            <dt>alternate groups</dt>
            <dd>{(s?.alternate_groups ?? 0).toLocaleString()}</dd>
            <dt>not related</dt>
            <dd>{(s?.false_positives ?? 0).toLocaleString()}</dd>
            <dt>files with a perceptual hash</dt>
            <dd>{(s?.files_with_phash ?? 0).toLocaleString()}</dd>
          </dl>
        </section>
        <section className="card dupes-search">
          <h3>find more pairs</h3>
          <p className="muted small-note">
            Compares every perceptual hash with every other and queues the pairs within the distance. Hydrus's default is 4; 0 finds exact matches only.
          </p>
          <div className="row">
            <label className="inline">
              distance
              <Select value={distance} onChange={(e) => setDistance(Number(e.target.value))}>
                {DISTANCES.map((d) => (
                  <option key={d} value={d}>
                    {d}
                  </option>
                ))}
              </Select>
            </label>
            <span className="spacer" />
            <button className="primary" disabled={search.isPending} onClick={() => search.mutate()}>
              {search.isPending ? "searching…" : "search"}
            </button>
          </div>
        </section>
        <BatchCard policy={policy} setPolicy={setPolicy} pending={s?.pending_pairs ?? 0} onDone={invalidate} onStatus={onStatus} />
        <section className="card dupes-keys">
          <h3>keys</h3>
          <ul className="key-help">
            <li>
              <kbd>1</kbd> left is better, trash the right
            </li>
            <li>
              <kbd>2</kbd> right is better, trash the left
            </li>
            <li>
              <kbd>3</kbd> same quality, keep both
            </li>
            <li>
              <kbd>d</kbd> mark the differences in red
            </li>
            <li>
              <kbd>4</kbd> alternates
            </li>
            <li>
              <kbd>5</kbd> not related
            </li>
            <li>
              <kbd>space</kbd> skip for now
            </li>
          </ul>
          <p className="muted small-note">
            "better" copies the other's tags and urls onto the keeper before it goes to the trash, as the merge toggle and the tag choice in "settle in bulk"
            say.
          </p>
        </section>
        {error && <p className="error">{error}</p>}
      </aside>
      <div className="dupes-main">
        {!pair && (
          <div className="dupes-empty">
            {pairs.isLoading ? <p className="muted">loading…</p> : <p className="muted">nothing waiting. run a search to find pairs.</p>}
          </div>
        )}
        {pair && (
          <>
            <div className="dupes-pair">
              <Side
                file={pair.a}
                tags={pair.a_tags}
                otherTags={pair.b_tags}
                origins={pair.a_origins}
                other={pair.b}
                diff={diff}
                mask={differences.found?.a ?? null}
                diffNote={diffNote}
                onDiff={toggleDiff}
                label="left"
                view={view}
                setView={setView}
                onCompare={() => setCompare((v) => !v)}
              />
              <Side
                file={pair.b}
                tags={pair.b_tags}
                otherTags={pair.a_tags}
                origins={pair.b_origins}
                other={pair.a}
                diff={diff}
                mask={differences.found?.b ?? null}
                diffNote={diffNote}
                onDiff={toggleDiff}
                label="right"
                view={view}
                setView={setView}
                onCompare={() => setCompare((v) => !v)}
              />
            </div>
            {compare && <TagCompare a={pair.a.id} b={pair.b.id} onClose={() => setCompare(false)} />}
            <Actions
              pair={pair}
              weights={policy.weights}
              mergeTags={policy.merge_tags}
              mergeUrls={policy.merge_urls}
              pending={decide.isPending}
              shown={list.length}
              total={Number(pairs.data?.total ?? 0)}
              act={act}
              merge={merge}
              onMerge={setMerge}
            />
          </>
        )}
      </div>
    </div>
  );
}

/// The decision bar: "left is better" under the left file, "right is
/// better" under the right, the neutral choices between, and the scored
/// verdict colouring the side the weights favour.
function Actions({
  pair,
  pending,
  shown,
  total,
  act,
  merge,
  onMerge,
  weights,
  mergeTags,
  mergeUrls,
}: {
  pair: PotentialPairInfo;
  pending: boolean;
  shown: number;
  total: number;
  act: (w: "a-better" | "b-better" | "same" | "alternates" | "unrelated" | "skip") => void;
  merge: boolean;
  onMerge: (v: boolean) => void;
  weights: VerdictWeights;
  mergeTags: MergeTags;
  mergeUrls: boolean;
}) {
  const v = verdict(pair, weights);
  const mergeWhat =
    [mergeTags === "all" ? "tags" : mergeTags === "non_ai" ? "tags (except AI's)" : "", mergeUrls ? "urls" : ""].filter(Boolean).join(" and ") || "nothing";
  const strength = v.confidence >= 0.5 ? "clearly" : v.confidence >= 0.25 ? "probably" : "slightly";
  const reasons = (v.lean === "a" ? v.forA : v.forB).join(", ");
  return (
    <div className="dupes-actions-wrap">
    <div className="dupes-actions">
      <div className="act-side left">
        <button className={"small better" + (v.lean === "a" ? " recommended" : "")} disabled={pending} onClick={() => act("a-better")} title="1">
          ◀ left is better
        </button>
        {v.lean === "a" && (
          <span className="verdict">
            {strength} better · {reasons}
          </span>
        )}
      </div>
      <div className="act-middle">
        <span className="muted small-note">
          distance {pair.distance} · {shown} shown of {total.toLocaleString()} waiting
          {v.lean === null ? " · even on every factor" : ""}
        </span>
        <div className="act-neutral">
          <button className="small" disabled={pending} onClick={() => act("same")} title="3">
            same, keep both
          </button>
          <button className="small" disabled={pending} onClick={() => act("alternates")} title="4">
            alternates
          </button>
          <button className="small" disabled={pending} onClick={() => act("unrelated")} title="5">
            not related
          </button>
          <button className="small link" onClick={() => act("skip")} title="space">
            skip
          </button>
        </div>
        <label className="inline merge-toggle" title="when one side is better or both are kept, copy the other copy's tags and urls onto the keeper first">
          <input type="checkbox" checked={merge} onChange={(e) => onMerge(e.target.checked)} />
          merge {mergeWhat} onto the keeper
        </label>
      </div>
      <div className="act-side right">
        {v.lean === "b" && (
          <span className="verdict">
            {strength} better · {reasons}
          </span>
        )}
        <button className={"small better" + (v.lean === "b" ? " recommended" : "")} disabled={pending} onClick={() => act("b-better")} title="2">
          right is better ▶
        </button>
      </div>
    </div>
    </div>
  );
}

/// How the pair is looked at: `s` times the fitted size, moved by x and y
/// pixels from the middle of its frame. Both pictures use the same one.
type PairView = { s: number; x: number; y: number };
const FITTED: PairView = { s: 1, x: 0, y: 0 };
const MAX_ZOOM = 24;

/// Keeps the picture's frame over the stage: no dragging it off to nothing.
function clampView(v: PairView, w: number, h: number): PairView {
  const mx = ((v.s - 1) * w) / 2;
  const my = ((v.s - 1) * h) / 2;
  return { s: v.s, x: Math.min(mx, Math.max(-mx, v.x)), y: Math.min(my, Math.max(-my, v.y)) };
}

function Side({
  file,
  tags,
  otherTags,
  origins,
  other,
  label,
  view,
  setView,
  onCompare,
  diff,
  mask,
  diffNote,
  onDiff,
}: {
  file: FileSummary;
  tags: bigint | number;
  otherTags: bigint | number;
  origins: TagOrigins;
  other: FileSummary;
  label: string;
  view: PairView;
  setView: (f: (v: PairView) => PairView) => void;
  onCompare: () => void;
  diff: boolean;
  mask: string | null;
  diffNote: string;
  onDiff: () => void;
}) {
  const client = useClient();
  const blurred = useBlurred(client);
  const stage = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; y: number } | null>(null);
  const [dragging, setDragging] = useState(false);
  // The wheel zooms around the pointer. React's wheel listener is passive,
  // so a native one, to keep the page from scrolling too.
  useEffect(() => {
    const el = stage.current;
    if (!el || !file.mime.startsWith("image/")) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const r = el.getBoundingClientRect();
      const cx = e.clientX - r.left - r.width / 2;
      const cy = e.clientY - r.top - r.height / 2;
      const step = Math.exp(-e.deltaY * (e.deltaMode === 1 ? 0.05 : 0.0015));
      setView((v) => {
        const s = Math.min(MAX_ZOOM, Math.max(1, v.s * step));
        const k = s / v.s;
        return clampView({ s, x: cx - (cx - v.x) * k, y: cy - (cy - v.y) * k }, r.width, r.height);
      });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [file.mime, setView]);
  const px = (f: FileSummary) => (f.width && f.height ? f.width * f.height : 0);
  const better = (mine: number, theirs: number) => (mine > theirs ? " better" : mine < theirs ? " worse" : "");
  const image = file.mime.startsWith("image/");
  return (
    <div className="dupes-side-file">
      <div
        ref={stage}
        className={"dupes-stage" + (blurred(file.id) ? " stream-blur" : "") + (image && view.s > 1 ? " zoomed" : "") + (dragging ? " dragging" : "")}
        title={image ? "wheel zooms both pictures · drag moves them · double-click fits them again" : undefined}
        onPointerDown={(e) => {
          if (!image || e.button !== 0 || view.s <= 1) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { x: e.clientX, y: e.clientY };
          setDragging(true);
        }}
        onPointerMove={(e) => {
          const from = drag.current;
          if (!from) return;
          const r = e.currentTarget.getBoundingClientRect();
          const [dx, dy] = [e.clientX - from.x, e.clientY - from.y];
          drag.current = { x: e.clientX, y: e.clientY };
          setView((v) => clampView({ s: v.s, x: v.x + dx, y: v.y + dy }, r.width, r.height));
        }}
        onPointerUp={() => {
          drag.current = null;
          setDragging(false);
        }}
        onPointerCancel={() => {
          drag.current = null;
          setDragging(false);
        }}
        onDoubleClick={() => image && setView(() => FITTED)}
      >
        {image ? (
          <>
            <img
              src={client.contentUrl(file.id)}
              alt=""
              draggable={false}
              style={{ transform: `translate(${view.x}px, ${view.y}px) scale(${view.s})` }}
            />
            {mask && <img className="dupes-diff" src={mask} alt="" draggable={false} style={{ transform: `translate(${view.x}px, ${view.y}px) scale(${view.s})` }} />}
            <button
              type="button"
              className={"dupes-diff-toggle" + (diff ? " on" : "")}
              aria-pressed={diff}
              title="mark in red where the two pictures differ, on the one that has more there (d)"
              onPointerDown={(e) => e.stopPropagation()}
              onDoubleClick={(e) => e.stopPropagation()}
              onClick={onDiff}
            >
              {diffNote}
            </button>
            {view.s > 1 && <span className="dupes-zoom">{Math.round(view.s * 100)}%</span>}
          </>
        ) : (
          <video src={client.contentUrl(file.id)} controls muted loop controlsList="nofullscreen" onDoubleClick={(e) => e.preventDefault()} />
        )}
      </div>
      <div className="dupes-facts" onClick={onCompare} {...pressable(onCompare)} title="compare tags and details of both files">
        <div className="fact-head">
          <b>{label}</b>
          <span className="muted">file {file.id}</span>
          {file.inbox && <span className="chip">inbox</span>}
        </div>
        <div className={"fact" + better(px(file), px(other))}>
          {file.width}×{file.height}
        </div>
        <div className={"fact" + better(file.size, other.size)}>{formatSize(file.size)}</div>
        <div className="fact">{file.mime_name}</div>
        <div
          className={"fact" + better(Number(tags), Number(otherTags))}
          title={`${origins.manual} by hand · ${origins.organic} from the downloader · ${origins.ai} by AI`}
        >
          {Number(tags)} tags
          {Number(origins.ai) > 0 ? ` · ${Number(origins.ai)} AI` : ""}
        </div>
        <div className="fact muted">imported {new Date(Number(file.import_time_ms)).toLocaleDateString()}</div>
        {file.creators.length > 0 && <div className="fact muted">{file.creators.join(", ")}</div>}
      </div>
    </div>
  );
}

/// Settle pairs in bulk: pick what counts, how sure the verdict has to be,
/// what to merge, then preview (a dry run) and run.
function BatchCard({
  policy,
  setPolicy,
  pending,
  onDone,
  onStatus,
}: {
  policy: BatchPolicy;
  setPolicy: (f: (p: BatchPolicy) => BatchPolicy) => void;
  pending: number;
  onDone: () => void;
  onStatus: (s: string) => void;
}) {
  const client = useClient();
  const [preview, setPreview] = useState<BatchResult | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(true);
  const run = useMutation({
    mutationFn: (dry: boolean) => client.batchDuplicates({ ...policy, dry_run: dry }),
    onSuccess: (r) => {
      setError(null);
      if (r.dry_run) {
        setPreview(r);
        return;
      }
      setPreview(null);
      setConfirm(false);
      onDone();
      const text = `settled ${r.decided.toLocaleString()} of ${r.considered.toLocaleString()} pairs; ${r.skipped_unsure.toLocaleString()} unsure, ${r.skipped_even.toLocaleString()} even, ${r.skipped_far.toLocaleString()} outside the range`;
      onStatus(`duplicates: ${text}`);
      void client.notify({ kind: "success", title: "duplicates <good>settled in bulk</good>", body: text, ttl_ms: 15_000, id: null }).catch(() => {});
    },
    onError: (e) => {
      setConfirm(false);
      setError((e as Error).message);
    },
  });
  const setWeight = (key: keyof VerdictWeights, weight: number) =>
    setPolicy((p) => ({ ...p, weights: { ...p.weights, [key]: Math.max(0, Math.min(9, Math.round(weight))) } }));
  const inPlay = FACTORS.filter((f) => policy.weights[f.key] > 0).length;
  const pct = (x: number) => `${Math.round(x * 100)}%`;
  return (
    <section className="card dupes-batch">
      <div className="row">
        <h3>settle in bulk</h3>
        <span className="spacer" />
        <button className="small link" onClick={() => setOpen((v) => !v)}>
          {open ? "hide" : "show"}
        </button>
      </div>
      {open && (
        <>
          <p className="muted small-note">
            Decides every waiting pair the way the verdict would: the copy that wins more weight stays, the other goes. Tick what counts and how much; a factor
            you do not care about gets no say.
          </p>
          <div className="batch-factors">
            {FACTORS.map((f) => {
              const w = policy.weights[f.key];
              return (
                <label key={f.key} className={"batch-factor" + (w > 0 ? "" : " off")} title={f.hint}>
                  <input type="checkbox" checked={w > 0} onChange={(e) => setWeight(f.key, e.target.checked ? DEFAULT_WEIGHTS[f.key] : 0)} />
                  <span className="factor-name">{f.label}</span>
                  <input
                    className="weight"
                    type="number"
                    min={0}
                    max={9}
                    value={w}
                    disabled={w === 0}
                    onChange={(e) => setWeight(f.key, Number(e.target.value))}
                    aria-label={`weight of ${f.label}`}
                  />
                </label>
              );
            })}
          </div>
          <div className="form-rows batch-grid">
            <label className="inline">
              <span className="field-name">how sure</span>
              <span className="field-controls">
                <Select value={String(policy.min_confidence)} onChange={(e) => setPolicy((p) => ({ ...p, min_confidence: Number(e.target.value) }))}>
                  {CONFIDENCE.map((c) => (
                    <option key={c.value} value={String(c.value)} title={c.hint}>
                      {c.label}
                    </option>
                  ))}
                </Select>
              </span>
            </label>
            <label className="inline" title="one pass per distance, closest first; the same number twice is a single pass">
              <span className="field-name">distance</span>
              <span className="field-controls">
                <Select
                  className="distance"
                  value={policy.min_distance}
                  onChange={(e) =>
                    setPolicy((p) => ({ ...p, min_distance: Number(e.target.value), max_distance: Math.max(p.max_distance, Number(e.target.value)) }))
                  }
                >
                  {DISTANCES.map((d) => (
                    <option key={d} value={d}>
                      {d === 0 ? "0 (exact)" : d}
                    </option>
                  ))}
                </Select>
                to
                <Select
                  className="distance"
                  value={policy.max_distance}
                  onChange={(e) =>
                    setPolicy((p) => ({ ...p, max_distance: Number(e.target.value), min_distance: Math.min(p.min_distance, Number(e.target.value)) }))
                  }
                >
                  {DISTANCES.map((d) => (
                    <option key={d} value={d}>
                      {d === 0 ? "0 (exact)" : d}
                    </option>
                  ))}
                </Select>
              </span>
            </label>
            <label className="inline">
              <span className="field-name">merge</span>
              <span className="field-controls">
                <Select value={policy.merge_tags} onChange={(e) => setPolicy((p) => ({ ...p, merge_tags: e.target.value as MergeTags }))}>
                  {MERGE_TAGS.map((m) => (
                    <option key={m.value} value={m.value}>
                      {m.label}
                    </option>
                  ))}
                </Select>
              </span>
            </label>
            <label className="inline">
              <span className="field-name">at most</span>
              <span className="field-controls">
                <input
                  className="weight limit"
                  type="number"
                  min={1}
                  max={100000}
                  value={policy.limit}
                  onChange={(e) => setPolicy((p) => ({ ...p, limit: Math.max(1, Number(e.target.value) || 1) }))}
                />
                pairs
              </span>
            </label>
          </div>
          <label className="inline">
            <input type="checkbox" checked={policy.merge_urls} onChange={(e) => setPolicy((p) => ({ ...p, merge_urls: e.target.checked }))} />
            merge urls onto the keeper
          </label>
          <label className="inline">
            <input type="checkbox" checked={policy.delete_other} onChange={(e) => setPolicy((p) => ({ ...p, delete_other: e.target.checked }))} />
            send the losing copy to the trash
          </label>
          {preview && (
            <div className="batch-result">
              <div>
                <b>{preview.decided.toLocaleString()}</b> of {preview.considered.toLocaleString()} pairs would be settled
                {preview.skipped_unsure > 0 ? ` · ${preview.skipped_unsure.toLocaleString()} not sure enough` : ""}
                {preview.skipped_even > 0 ? ` · ${preview.skipped_even.toLocaleString()} even` : ""}
                {preview.skipped_far > 0 ? ` · ${preview.skipped_far.toLocaleString()} outside the range` : ""}
              </div>
              {preview.passes.length > 1 && (
                <div className="muted small-note">
                  {preview.passes.map((p) => `distance ${p.distance}: ${p.decided.toLocaleString()} of ${p.considered.toLocaleString()}`).join(" · ")}
                </div>
              )}
              {preview.sample.length > 0 && (
                <ul className="batch-sample">
                  {preview.sample.slice(0, 8).map((d) => (
                    <li key={`${d.keep}-${d.other}`}>
                      keep <b>#{d.keep}</b> over #{d.other} · {pct(d.confidence)} · {d.reasons.join(", ")}
                    </li>
                  ))}
                  {preview.sample.length > 8 && (
                    <li className="muted">
                      and {preview.sample.length - 8} more in the first {preview.sample.length}…
                    </li>
                  )}
                </ul>
              )}
            </div>
          )}
          {error && <p className="error">{error}</p>}
          <div className="row">
            <span className="muted small-note">
              {inPlay} of {FACTORS.length} factors · {pending.toLocaleString()} waiting
            </span>
            <span className="spacer" />
            <button disabled={run.isPending || inPlay === 0} onClick={() => run.mutate(true)}>
              {run.isPending && run.variables === true ? "previewing…" : "preview"}
            </button>
            <button className="primary" disabled={run.isPending || inPlay === 0 || pending === 0} onClick={() => setConfirm(true)}>
              run
            </button>
          </div>
        </>
      )}
      {confirm && (
        <ConfirmDialog
          title="settle duplicates in bulk?"
          body={`Up to ${policy.limit.toLocaleString()} pairs get decided by the weights, ${policy.min_distance === policy.max_distance ? `at distance ${policy.max_distance}` : `one pass per distance from ${policy.min_distance} to ${policy.max_distance}`}${policy.delete_other ? ", and each losing copy goes to the trash" : ""}. ${
            policy.merge_tags === "none" && !policy.merge_urls
              ? "Nothing is merged."
              : `The keeper gets the other's ${policy.merge_tags === "all" ? "tags" : policy.merge_tags === "non_ai" ? "tags, except an AI's," : ""}${policy.merge_tags !== "none" && policy.merge_urls ? " and " : ""}${policy.merge_urls ? "urls" : ""}.`
          }${preview ? ` The preview said ${preview.decided.toLocaleString()} pairs.` : " Preview first to see how many."}`}
          confirmLabel="run"
          focus="confirm"
          pending={run.isPending}
          onConfirm={() => run.mutate(false)}
          onCancel={() => setConfirm(false)}
        />
      )}
    </section>
  );
}

/// Both files' tags side by side: only on the left, on both, only on the
/// right, with the service each comes from and AI-applied ones marked.
function TagCompare({ a, b, onClose }: { a: number; b: number; onClose: () => void }) {
  const client = useClient();
  const da = useQuery({ queryKey: ["detail", a], queryFn: () => client.detail(a) });
  const db = useQuery({ queryKey: ["detail", b], queryFn: () => client.detail(b) });
  const flat = (d: FileDetail | undefined) => {
    const out = new Map<string, { service: string; ai: boolean }>();
    for (const svc of d?.tags ?? []) for (const t of svc.tags) if (!out.has(t)) out.set(t, { service: svc.service_name, ai: svc.ai.includes(t) });
    return out;
  };
  const ta = flat(da.data);
  const tb = flat(db.data);
  const only = (x: Map<string, { service: string; ai: boolean }>, y: Map<string, unknown>) => [...x.keys()].filter((t) => !y.has(t)).sort();
  const both = [...ta.keys()].filter((t) => tb.has(t)).sort();
  const Col = ({ title, tags, from }: { title: string; tags: string[]; from: Map<string, { service: string; ai: boolean }> }) => (
    <div className="compare-col">
      <div className="compare-head">
        <b>{title}</b>
        <span className="muted">{tags.length}</span>
      </div>
      {tags.length === 0 && <span className="muted small-note">none</span>}
      {tags.map((t) => (
        <span key={t} className={"tag-chip " + namespaceClass(t)} title={from.get(t)?.service}>
          <span className="tag">{t}</span>
          {from.get(t)?.ai && <span className="ai-badge">AI</span>}
        </span>
      ))}
    </div>
  );
  return (
    <div className="tag-compare">
      <div className="compare-bar">
        <b>tags</b>
        <span className="muted">
          {da.data ? `${ta.size} left` : "…"} · {both.length} shared · {db.data ? `${tb.size} right` : "…"}
        </span>
        <span className="spacer" />
        <button className="small" onClick={onClose}>
          close
        </button>
      </div>
      <div className="compare-cols">
        <Col title="only left" tags={only(ta, tb)} from={ta} />
        <Col title="both" tags={both} from={ta} />
        <Col title="only right" tags={only(tb, ta)} from={tb} />
      </div>
    </div>
  );
}

export type { PotentialPairInfo };
