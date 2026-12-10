import { useLayoutEffect, useRef, useState } from "react";

/// A count on a button, in a notch cut from the button's top-right corner:
/// the count's pill sits in the corner and the box's edge bends around it,
/// a gap away, with rounded joins where it leaves the top and right edges
/// (the shape CSS `border-shape` will draw one day; drawn here as a path,
/// so every browser has it). The desktop app's `kit::chrome::notched_box`
/// draws the same shape with the same measures.
///
/// Any button can carry one. The button sets its box's colours as custom
/// properties instead of `background` and `border-color`, so the box can be
/// drawn notched while there is a count:
///
/// ```css
/// .my-btn { background: var(--box-bg); border-color: var(--box-line); --box-bg: …; --box-line: …; }
/// .my-btn:hover { --box-bg: …; }
/// ```
///
/// and holds `<NotchedCount count={…} />` (positioned against it: give the
/// button `position: relative`). With a count, the button's own background,
/// border and shadow step aside (styles.css, `:has(> .notch-box)`) and the
/// notched box is drawn in their place; without one, nothing changes. `--box-filter` adds a drop shadow
/// to the notched box. Sizes in CSS pixels:
export const BADGE = 10; // the count's pill: its height's half, and its ends' radius
export const NOTCH_GAP = 3; // between the pill and the box's edge
export const NOTCH_IN = 10; // the pill's right end's centre, this far in from the top and the right
export const JOIN = 6; // the rounded joins' radius

/// The box's outline, `w` × `h` with corners of `corner`, inset half a
/// pixel so a 1 px line on it is crisp. `len`: how much longer than a
/// circle the count's pill is (0 for one or two digits); `null` for no
/// notch.
export function notchPath(w: number, h: number, corner: number, len: number | null): string {
  const o = 0.5;
  const R = Math.max(0, Math.min(corner, w / 2, h / 2));
  const L = o;
  const T = o;
  const Rt = w - o;
  const B = h - o;
  const n = (v: number) => v.toFixed(2);
  if (len === null) {
    return (
      `M${L + R},${T} L${Rt - R},${T} A${R},${R} 0 0 1 ${Rt},${T + R} L${Rt},${B - R} A${R},${R} 0 0 1 ${Rt - R},${B} ` +
      `L${L + R},${B} A${R},${R} 0 0 1 ${L},${B - R} L${L},${T + R} A${R},${R} 0 0 1 ${L + R},${T} Z`
    );
  }
  const r = BADGE + NOTCH_GAP;
  const f = JOIN;
  const cy = NOTCH_IN;
  const cr = w - NOTCH_IN; // the pill's right end's centre
  // its left end's centre, kept clear of the box's left edge
  const reach = Math.sqrt((r + f) ** 2 - (NOTCH_IN - f) ** 2);
  const cl = Math.max(cr - Math.max(0, len), L + f + reach);
  // each join's centre is f inside its edge and r + f from its end's centre
  const f1 = { x: cl - reach, y: T + f };
  const f2 = { x: Rt - f, y: cy + reach };
  const touch = (c: { x: number; y: number }, to: { x: number; y: number }) => {
    const dx = to.x - c.x;
    const dy = to.y - c.y;
    const d = Math.hypot(dx, dy);
    return { x: c.x + (dx / d) * f, y: c.y + (dy / d) * f };
  };
  const t1 = touch(f1, { x: cl, y: cy });
  const t2 = touch(f2, { x: cr, y: cy });
  // on a narrow box the top-left corner gives way to the left join, on a
  // short one the bottom-right corner to the right join
  const tl = Math.max(0, Math.min(R, f1.x - L));
  const low = Math.max(0, Math.min(R, B - f2.y));
  // round the notch the long way: down the pill's left end (counter-
  // clockwise), along under it, up its right end
  return (
    `M${L + tl},${T} L${n(f1.x)},${T} A${f},${f} 0 0 1 ${n(t1.x)},${n(t1.y)} ` +
    `A${r},${r} 0 0 0 ${n(cl)},${n(cy + r)} L${n(cr)},${n(cy + r)} A${r},${r} 0 0 0 ${n(t2.x)},${n(t2.y)} ` +
    `A${f},${f} 0 0 1 ${Rt},${n(f2.y)} L${Rt},${n(B - low)} A${low},${low} 0 0 1 ${n(Rt - low)},${B} ` +
    `L${L + R},${B} A${R},${R} 0 0 1 ${L},${B - R} L${L},${T + tl} A${tl},${tl} 0 0 1 ${L + tl},${T} Z`
  );
}

/// The count in its notch (see the top of this file). `count`: what to
/// show, or null/empty for nothing (and no notch).
export function NotchedCount({ count }: { count: string | number | null | undefined }) {
  const shown = count === null || count === undefined || count === "" ? null : String(count);
  const layer = useRef<HTMLSpanElement>(null);
  const pill = useRef<HTMLSpanElement>(null);
  const [shape, setShape] = useState<{ w: number; h: number; corner: number; len: number; border: number } | null>(null);

  useLayoutEffect(() => {
    const host = layer.current?.parentElement;
    if (!host || shown === null) return;
    const measure = () => {
      const corner = parseFloat(getComputedStyle(host).borderTopLeftRadius) || 0;
      const len = Math.max(0, (pill.current?.offsetWidth ?? 2 * BADGE) - 2 * BADGE);
      // drawn over the whole box, its border too
      setShape({ w: host.offsetWidth, h: host.offsetHeight, corner, len, border: host.clientTop });
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(host);
    if (pill.current) ro.observe(pill.current);
    return () => ro.disconnect();
  }, [shown]);

  if (shown === null) return null;
  const d = shape ? notchPath(shape.w, shape.h, shape.corner, shape.len) : null;
  const out = -(shape?.border ?? 0);
  return (
    <>
      <span ref={layer} className="notch-box" aria-hidden="true" style={{ inset: out }}>
        {d && <span className="notch-fill" style={{ clipPath: `path('${d}')` }} />}
        {d && shape && (
          <svg className="notch-line" width={shape.w} height={shape.h}>
            <path d={d} />
          </svg>
        )}
      </span>
      <span ref={pill} className={"notch-count" + (shown.length > 2 ? " many" : "")} style={{ top: out, right: out }}>
        {shown}
      </span>
    </>
  );
}
