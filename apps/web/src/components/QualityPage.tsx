import { useEffect, useRef } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useClient } from "../api/context";
import type { Page, QueryState } from "../state/pages";
import SearchPage from "./SearchPage";
import Select from "./Select";

/// Low quality pictures: the quality scan's findings as a files page. The
/// scan looks at every picture once and estimates how much it was blown
/// up; this page lists the ones whose detail is worth less than a chosen
/// size (small pictures and enlarged ones together), or the enlarged ones
/// alone. Under the bar it is an ordinary files page: tags narrow it, and
/// what is picked can be trashed, tagged or opened as anywhere else.
const SIZES = [300, 400, 600, 800, 1000, 1500, 2000];
const FACTORS = [1.5, 2, 3, 4, 6];
const QUALITY = /^system:(detail|enlarged)/;

export function qualityTerms(): string[] {
  return ["system:detail<600"];
}

export default function QualityPage(props: {
  page: Page;
  active: boolean;
  onQueryChange: (q: QueryState) => void;
  onPageChange: (patch: Partial<Page>) => void;
  onOpenSearch: (q: Partial<QueryState>, name?: string) => void;
  onStatus: (s: string) => void;
  onTotal: (total: number) => void;
  onLibraryChanged: () => void;
}) {
  const { page, active, onQueryChange, onStatus } = props;
  const client = useClient();
  const qc = useQueryClient();
  const stats = useQuery({
    queryKey: ["quality"],
    queryFn: () => client.qualityStats(),
    enabled: active,
    refetchInterval: (q) => (q.state.data?.running ? 2000 : false),
  });
  const s = stats.data;
  // What is listed follows the scan: read again every so often while it
  // runs, and once more when it ends.
  const seen = useRef<{ scanned: number; running: boolean } | null>(null);
  useEffect(() => {
    if (!s) return;
    const scanned = Number(s.scanned);
    const was = seen.current;
    if (was && ((was.running && !s.running) || scanned - was.scanned >= 200)) {
      void qc.invalidateQueries({ queryKey: ["search"] });
      seen.current = { scanned, running: s.running };
    } else if (!was) {
      seen.current = { scanned, running: s.running };
    } else {
      was.running = s.running;
    }
  }, [s, qc]);
  const scan = useMutation({
    mutationFn: (again: boolean) => client.qualityScan(again),
    onSuccess: (r) => {
      qc.setQueryData(["quality"], r);
      onStatus("quality scan started");
    },
    onError: (e) => onStatus(String((e as Error).message || e)),
  });
  const stop = useMutation({
    mutationFn: () => client.qualityStop(),
    onSuccess: (r) => {
      qc.setQueryData(["quality"], r);
      void qc.invalidateQueries({ queryKey: ["search"] });
      onStatus("quality scan stopped");
    },
  });

  const term = page.query.terms.find((t) => QUALITY.test(t)) ?? qualityTerms()[0];
  const byDetail = term.startsWith("system:detail");
  const number = Number(term.replace(/^[^<>=]*[<>=]+/, "")) || (byDetail ? 600 : 2);
  const setTerm = (next: string) => onQueryChange({ ...page.query, terms: [next, ...page.query.terms.filter((t) => !QUALITY.test(t))] });
  // a page whose term was taken out by hand gets it back: without it this is every file
  useEffect(() => {
    if (!page.query.terms.some((t) => QUALITY.test(t))) setTerm(qualityTerms()[0]);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [page.query.terms]);

  const files = Number(s?.files ?? 0);
  const scanned = Number(s?.scanned ?? 0);
  const left = Math.max(0, files - scanned);
  return (
    <div className="quality-page">
      <section className="card quality-bar">
        <div className="quality-pick">
          <Select value={byDetail ? "detail" : "enlarged"} onChange={(e) => setTerm(e.target.value === "detail" ? "system:detail<600" : "system:enlarged>=2")}>
            <option value="detail">little detail: small, or blown up</option>
            <option value="enlarged">blown up only</option>
          </Select>
          {byDetail ? (
            <label className="inline">
              <span className="field-name">detail worth less than</span>
              <Select value={String(number)} onChange={(e) => setTerm(`system:detail<${e.target.value}`)}>
                {[...new Set([...SIZES, number])]
                  .sort((a, b) => a - b)
                  .map((n) => (
                    <option key={n} value={String(n)}>
                      {n.toLocaleString()} px on the long side
                    </option>
                  ))}
              </Select>
            </label>
          ) : (
            <label className="inline">
              <span className="field-name">enlarged at least</span>
              <Select value={String(number)} onChange={(e) => setTerm(`system:enlarged>=${e.target.value}`)}>
                {[...new Set([...FACTORS, number])]
                  .sort((a, b) => a - b)
                  .map((n) => (
                    <option key={n} value={String(n)}>
                      {n}×
                    </option>
                  ))}
              </Select>
            </label>
          )}
        </div>
        <div className="quality-scan">
          <span className="muted small-note">
            {!s
              ? "…"
              : s.running
                ? `scanning: ${scanned.toLocaleString()} of ${files.toLocaleString()} files looked at (${((100 * scanned) / (files || 1)).toFixed(1)}%)`
                : left > 0
                  ? `${left.toLocaleString()} of ${files.toLocaleString()} files not looked at yet: only scanned files are listed`
                  : `all ${files.toLocaleString()} files looked at · ${Number(s.enlarged).toLocaleString()} look blown up`}
          </span>
          {s?.running && (
            <div className="job-bar quality-progress" role="progressbar" aria-label="quality scan progress" aria-valuemin={0} aria-valuemax={files || 1} aria-valuenow={scanned}>
              {/* never thinner than a sliver, so a scan that has just begun still shows */}
              <span className="job-fill" style={{ width: `${Math.max(2, (100 * scanned) / (files || 1))}%` }} />
            </div>
          )}
          {s?.running ? (
            <button className="small" disabled={stop.isPending} onClick={() => stop.mutate()}>
              stop
            </button>
          ) : (
            <>
              <button className="small primary" disabled={!s || left === 0 || scan.isPending} onClick={() => scan.mutate(false)} title="look at the files not seen yet; each picture is read once, so a large library takes a while">
                {scanned === 0 ? "scan the library" : "scan the rest"}
              </button>
              {scanned > 0 && (
                <button className="small" disabled={scan.isPending} onClick={() => scan.mutate(true)} title="forget what was found and look at every file again">
                  scan again
                </button>
              )}
            </>
          )}
        </div>
        <p className="muted small-note quality-note">
          An estimate: a picture enlarged four times holds a quarter of its size in detail. Pictures that are soft everywhere (fog, a blurred photo) read as enlarged too.
        </p>
      </section>
      <div className="quality-body">
        <SearchPage {...props} />
      </div>
    </div>
  );
}
