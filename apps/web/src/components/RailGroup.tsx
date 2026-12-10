import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { ChevronDownIcon, ChevronUpIcon } from "./Icons";
import { NotchedCount } from "./Notched";
import { shimmer } from "../state/shimmer";

/// The bounce: a spring's damping (under 1 overshoots, once and a little)
/// and stiffness, and when it has settled. The desktop app's
/// `kit::chrome::spring`, the same numbers.
const ZETA = 0.55;
const OMEGA = 14;
const SETTLED = 0.9;

/// How far a spring let go at 0 has come `t` seconds later: 0 to 1, a
/// little past 1 (the bounce) and back.
export function spring(t: number): number {
  if (t <= 0) return 0;
  if (t >= SETTLED) return 1;
  const wd = OMEGA * Math.sqrt(1 - ZETA * ZETA);
  const decay = Math.exp(-ZETA * OMEGA * t);
  return 1 - decay * (Math.cos(wd * t) + ((ZETA * OMEGA) / wd) * Math.sin(wd * t));
}

/// Folded: the box this tall (the small rail's a little less).
const SHUT_H = 132;
const SHUT_H_SMALL = 110;
const ARROW_H = 30;
const PAD = 6;
const GAP = 8;
const KEPT = "hyrust.rail.admin-open";

/// Fades a scrolled list's edge where it has more (`.more-above`,
/// `.more-below`).
export function useScrollFades(ref: RefObject<HTMLElement | null>) {
  const update = useCallback(() => {
    const el = ref.current;
    if (!el) return;
    el.classList.toggle("more-above", el.scrollTop > 1);
    el.classList.toggle("more-below", el.scrollHeight - el.scrollTop - el.clientHeight > 1);
  }, [ref]);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    for (const c of el.children) ro.observe(c);
    el.addEventListener("scroll", update, { passive: true });
    return () => {
      ro.disconnect();
      el.removeEventListener("scroll", update);
    };
  }, [ref, update]);
  return update;
}

/// After a list that [`useScrollFades`] watches: a chevron, softly sinking,
/// while the list has more below (`.more-below + .more-hint`).
export function MoreBelow() {
  return (
    <span className="more-hint" aria-hidden="true">
      <ChevronDownIcon />
    </span>
  );
}

/// A group of rail buttons that folds away (the desktop app's
/// `kit::rail_group`): folded, a tall box with `label` on its side in the
/// title's rolling colours, lit like an open button when `lit` (one of its
/// pages is open), `count` in its corner's notch; pressed, it opens with a
/// bounce at its foot. Open, an arrow at its top, softly lifting, folds it
/// again the same way. It takes the room the rail has left and its buttons
/// scroll inside it; with too little room even for its arrow and a button
/// it opens whole and the rail scrolls. Open the first time; remembered.
export default function RailGroup({ label, lit, count, children }: { label: string; lit: boolean; count: string | null; children: ReactNode }) {
  const [open, setOpen] = useState(() => {
    try {
      return localStorage.getItem(KEPT) !== "0";
    } catch {
      return true;
    }
  });
  const box = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const name = useRef<HTMLSpanElement>(null);
  // when it last changed: none at first, so it starts settled
  const since = useRef(Number.NEGATIVE_INFINITY);
  const [, frame] = useState(0);
  const [room, setRoom] = useState<{ room: number; whole: number; btn: number; small: boolean } | null>(null);
  const still = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  useScrollFades(list);

  const turn = (to: boolean) => {
    since.current = still ? Number.NEGATIVE_INFINITY : performance.now();
    setOpen(to);
    try {
      localStorage.setItem(KEPT, to ? "1" : "0");
    } catch {
      /* kept for this visit only */
    }
  };

  // the room the rail leaves it, and how tall its buttons are together
  useLayoutEffect(() => {
    const el = box.current;
    const rail = el?.parentElement;
    if (!el || !rail) return;
    const measure = () => {
      const first = list.current?.firstElementChild as HTMLElement | null;
      const btn = first?.offsetHeight || 64;
      const n = list.current?.children.length ?? 0;
      const whole = 2 * PAD + ARROW_H + GAP + n * (btn + GAP) - GAP;
      const small = btn < 56;
      setRoom({ room: rail.clientHeight - el.offsetTop - 6, whole, btn, small });
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(rail);
    if (list.current) for (const c of list.current.children) ro.observe(c);
    return () => ro.disconnect();
  }, []);

  // the bounce, a frame at a time while it runs
  const t = (performance.now() - since.current) / 1000;
  const k = spring(t);
  useEffect(() => {
    if (k >= 1) return;
    const id = requestAnimationFrame(() => frame((n) => n + 1));
    return () => cancelAnimationFrame(id);
  });

  // the label's colours, about 30 a second while it shows
  const s = open ? k : 1 - k;
  const face = Math.min(1, Math.max(0, 1 - s * 2.5));
  useEffect(() => {
    const el = name.current;
    if (!el || lit || face <= 0) return;
    const letters = [...el.querySelectorAll<HTMLSpanElement>("span")];
    let id = 0;
    let last = 0;
    const paint = (now: number) => {
      id = requestAnimationFrame(paint);
      if (now - last < 33) return;
      last = now;
      const time = still ? 0 : now / 1000;
      const end = el.getBoundingClientRect().bottom;
      // read from the bottom up: its start is at the foot
      for (const c of letters) {
        const r = c.getBoundingClientRect();
        c.style.color = shimmer(end - (r.top + r.height / 2), r.width * 0.5, time, true);
      }
      if (still) cancelAnimationFrame(id);
    };
    id = requestAnimationFrame(paint);
    return () => {
      cancelAnimationFrame(id);
      for (const c of letters) c.style.color = "";
    };
  }, [lit, face > 0, still]);

  const shut = room?.small ? SHUT_H_SMALL : SHUT_H;
  const least = 2 * PAD + ARROW_H + GAP + (room?.btn ?? 64);
  const whole = room?.whole ?? shut;
  const openH = !room ? whole : room.room < least ? whole : Math.min(whole, room.room);
  const height = Math.max(room?.btn ?? 46, shut + (openH - shut) * s);
  const seen = Math.min(1, Math.max(0, s * 2 - 0.5));
  return (
    <div ref={box} className={"rail-group" + (lit && !open ? " lit" : "")} style={{ height }}>
      {!open && <NotchedCount count={count} />}
      {face > 0 && (
        <button
          className="rail-group-face"
          style={{ opacity: face }}
          onClick={() => !open && turn(true)}
          title={`${label}: press to show its buttons`}
          aria-expanded={open}
          tabIndex={open ? -1 : 0}
        >
          <span ref={name} className="rail-group-label">
            {[...label].map((c, i) => (
              <span key={i}>{c}</span>
            ))}
          </span>
        </button>
      )}
      <div className="rail-group-inside" style={{ opacity: seen, visibility: s > 0.1 ? "visible" : "hidden" }} inert={!open}>
        <button className="rail-group-arrow" onClick={() => open && turn(false)} title={`fold the ${label} buttons away`} aria-expanded={open}>
          <ChevronUpIcon />
        </button>
        <div ref={list} className="rail-group-list">
          {children}
        </div>
        <MoreBelow />
      </div>
    </div>
  );
}
