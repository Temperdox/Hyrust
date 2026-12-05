import { useEffect, useMemo, useRef, useState } from "react";

export interface Series {
  key: string;
  label: string;
  color: string;
  values: number[];
  /** Start hidden; the legend chip switches it on. */
  off?: boolean;
}

/// A plain SVG line chart with an area fill, hover readout and legend chips
/// that toggle series. Buckets are evenly spaced in time, `stepMs` apart,
/// starting at `fromMs`; `monthly` buckets label as months.
export default function LineChart({
  series,
  fromMs,
  stepMs,
  monthly = false,
  height = 220,
}: {
  series: Series[];
  fromMs: number;
  stepMs: number;
  monthly?: boolean;
  height?: number;
}) {
  const wrap = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(600);
  const [hidden, setHidden] = useState<Set<string>>(() => new Set(series.filter((s) => s.off).map((s) => s.key)));
  const [hover, setHover] = useState<number | null>(null);

  useEffect(() => {
    const el = wrap.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width;
      if (w) setWidth(Math.max(240, Math.floor(w)));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const n = series[0]?.values.length ?? 0;
  const pad = { l: 46, r: 14, t: 14, b: 26 };
  const iw = Math.max(1, width - pad.l - pad.r);
  const ih = Math.max(1, height - pad.t - pad.b);
  const visible = series.filter((s) => !hidden.has(s.key));
  const max = useMemo(() => {
    let m = 0;
    for (const s of visible) for (const v of s.values) if (v > m) m = v;
    return nice(m);
  }, [visible]);
  const x = (i: number) => pad.l + (n > 1 ? (i * iw) / (n - 1) : iw / 2);
  const y = (v: number) => pad.t + ih - (max ? (v / max) * ih : 0);

  const paths = visible.map((s) => {
    const pts = s.values.map((v, i) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`);
    const line = "M" + pts.join("L");
    const area = `${line}L${x(n - 1).toFixed(1)},${(pad.t + ih).toFixed(1)}L${x(0).toFixed(1)},${(pad.t + ih).toFixed(1)}Z`;
    return { s, line, area };
  });

  const ticks = [0, 0.25, 0.5, 0.75, 1].map((f) => ({ v: max * f, y: y(max * f) }));
  const labelEvery = Math.max(1, Math.ceil(n / Math.max(2, Math.floor(iw / 90))));
  const xLabels: { i: number; text: string }[] = [];
  for (let i = 0; i < n; i += labelEvery) xLabels.push({ i, text: dateLabel(fromMs + i * stepMs, monthly) });

  const onMove = (e: React.MouseEvent<SVGSVGElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const px = e.clientX - rect.left - pad.l;
    const i = Math.round((px / iw) * (n - 1));
    setHover(Math.max(0, Math.min(n - 1, i)));
  };

  return (
    <div className="linechart" ref={wrap}>
      <div className="chips">
        {series.map((s) => (
          <button
            key={s.key}
            className={"chip" + (hidden.has(s.key) ? "" : " active")}
            style={hidden.has(s.key) ? undefined : { background: s.color, borderColor: s.color }}
            onClick={() =>
              setHidden((h) => {
                const next = new Set(h);
                if (next.has(s.key)) next.delete(s.key);
                else next.add(s.key);
                return next;
              })
            }
          >
            {s.label}
          </button>
        ))}
      </div>
      <svg width={width} height={height} onMouseMove={onMove} onMouseLeave={() => setHover(null)}>
        {ticks.map((t) => (
          <g key={t.v}>
            <line x1={pad.l} x2={width - pad.r} y1={t.y} y2={t.y} className="grid" />
            <text x={pad.l - 8} y={t.y + 4} textAnchor="end" className="tick">
              {compact(t.v)}
            </text>
          </g>
        ))}
        {xLabels.map((l) => (
          <text key={l.i} x={x(l.i)} y={height - 8} textAnchor="middle" className="tick">
            {l.text}
          </text>
        ))}
        {paths.map((p) => (
          <g key={p.s.key}>
            <path d={p.area} fill={p.s.color} opacity="0.12" />
            <path d={p.line} fill="none" stroke={p.s.color} strokeWidth="2" strokeLinejoin="round" className="line" />
          </g>
        ))}
        {hover !== null && n > 0 && (
          <g>
            <line x1={x(hover)} x2={x(hover)} y1={pad.t} y2={pad.t + ih} className="cursor" />
            {paths.map((p) => (
              <circle key={p.s.key} cx={x(hover)} cy={y(p.s.values[hover] ?? 0)} r="3.5" fill={p.s.color} />
            ))}
          </g>
        )}
      </svg>
      {hover !== null && n > 0 && (
        <div className="readout" style={{ left: Math.min(width - 170, Math.max(0, x(hover) - 80)) }}>
          <div className="when">{dateLabel(fromMs + hover * stepMs, monthly, true)}</div>
          {visible.map((s) => (
            <div key={s.key}>
              <span className="swatch" style={{ background: s.color }} />
              {s.label}
              <b>{(s.values[hover] ?? 0).toLocaleString()}</b>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/** Round up to 1, 2 or 5 times a power of ten so the axis reads well. */
function nice(v: number): number {
  if (v <= 0) return 1;
  const p = Math.pow(10, Math.floor(Math.log10(v)));
  const f = v / p;
  const m = f <= 1 ? 1 : f <= 2 ? 2 : f <= 5 ? 5 : 10;
  return m * p;
}

function compact(v: number): string {
  if (v >= 1_000_000) return (v / 1_000_000).toFixed(v >= 10_000_000 ? 0 : 1) + "m";
  if (v >= 1000) return (v / 1000).toFixed(v >= 10_000 ? 0 : 1) + "k";
  return Math.round(v).toString();
}

function dateLabel(ms: number, monthly: boolean, long = false): string {
  const d = new Date(ms);
  if (monthly) return d.toLocaleDateString(undefined, { month: "short", year: "2-digit", timeZone: "UTC" });
  return d.toLocaleDateString(undefined, long ? { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" } : { month: "short", day: "numeric", timeZone: "UTC" });
}
