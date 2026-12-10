import { useEffect, useRef, useState, type CSSProperties } from "react";
import { useQuery } from "@tanstack/react-query";
import type { NoticeInfo } from "../api/bindings/NoticeInfo";
import { useClient } from "../api/context";
import {
  clearAll,
  clearToasts,
  dismiss,
  hideToast,
  markAllRead,
  setRemote,
  setRemoteHandlers,
  useNotices,
  usePermanentToasts,
  type Notice,
  showSiteSetup,
} from "../state/notifications";
import { BellIcon } from "./Icons";
import RichText from "./RichText";

function ago(ms: number): string {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} d ago`;
}

/// Keeps the store in step with the daemon's notices (refetched on every
/// notice event), and sends reads and dismissals back. A notice about a
/// job gets an "open" action.
export function NoticeSync({ onOpenJob }: { onOpenJob: (job: number, name: string) => void }) {
  const client = useClient();
  const list = useQuery({ queryKey: ["notices"], queryFn: () => client.notices(), refetchInterval: 60_000 });
  const open = useRef(onOpenJob);
  open.current = onOpenJob;
  useEffect(() => {
    setRemoteHandlers({
      markRead: (ids, all) => void client.markNoticesRead(ids, all).catch(() => {}),
      dismiss: (id) => void client.deleteNotice(id).catch(() => {}),
      clear: () => void client.clearNotices().catch(() => {}),
    });
    return () => setRemoteHandlers(null);
  }, [client]);
  useEffect(() => {
    if (!list.data) return;
    setRemote(list.data.map((n) => fromRemote(n, (job, title) => open.current(job, title))));
  }, [list.data]);
  return null;
}

function fromRemote(n: NoticeInfo, onOpenJob: (job: number, title: string) => void): Notice {
  const job = n.job == null ? null : Number(n.job);
  return {
    id: `r${n.id}`,
    remote: Number(n.id),
    job: job ?? undefined,
    kind: n.kind,
    title: n.title,
    body: n.body ?? undefined,
    created_ms: Number(n.at_ms),
    at_ms: Number(n.at_ms),
    // Absent: a short while. Zero: until dismissed.
    ttl_ms: n.ttl_ms == null ? 15_000 : Number(n.ttl_ms) === 0 ? null : Number(n.ttl_ms),
    toast: false,
    read: n.read,
    key: n.key ?? undefined,
    action: n.key?.startsWith("site-setup:")
      ? { label: "how to fix", run: () => showSiteSetup(`r${n.id}`) }
      : job == null
        ? undefined
        : { label: "open", run: () => onOpenJob(job, n.title) },
  };
}

/// The notched bell box: the count's circle sits in the box's top-right
/// corner and the box's edge bends around it, a gap away, with rounded
/// joins where it leaves the top and right edges (the shape CSS
/// `border-shape` will draw one day; drawn here as a path, so every browser
/// has it). Sizes in CSS pixels:
const BADGE = 10; // the count circle's radius
const NOTCH_GAP = 3; // between the circle and the box's edge
const NOTCH_IN = 10; // the circle's centre, this far in from the top and the right
const JOIN = 6; // the rounded joins' radius
const CORNER = 12; // the box's other corners

/// The box's outline, `w` × `h`, with the notch when `notched`, inset half
/// a pixel so the 1 px line is crisp.
export function bellPath(w: number, h: number, notched: boolean): string {
  const o = 0.5;
  const R = CORNER;
  const L = o;
  const T = o;
  const Rt = w - o;
  const B = h - o;
  const bottom = `L${Rt},${B - R} A${R},${R} 0 0 1 ${Rt - R},${B} L${L + R},${B} A${R},${R} 0 0 1 ${L},${B - R} L${L},${T + R} A${R},${R} 0 0 1 ${L + R},${T}`;
  if (!notched) return `M${L + R},${T} L${Rt - R},${T} A${R},${R} 0 0 1 ${Rt},${T + R} ${bottom} Z`;
  const r = BADGE + NOTCH_GAP;
  const f = JOIN;
  const cx = w - NOTCH_IN;
  const cy = NOTCH_IN;
  // each join's centre is f inside its edge and r + f from the notch's centre
  const reach = Math.sqrt((r + f) ** 2 - (NOTCH_IN - f) ** 2);
  const f1 = { x: cx - reach, y: T + f };
  const f2 = { x: Rt - f, y: cy + reach };
  const touch = (c: { x: number; y: number }) => {
    const dx = cx - c.x;
    const dy = cy - c.y;
    const d = Math.hypot(dx, dy);
    return { x: c.x + (dx / d) * f, y: c.y + (dy / d) * f };
  };
  const t1 = touch(f1);
  const t2 = touch(f2);
  // round the notch the long way (through its bottom-left), counter-clockwise
  const a1 = Math.atan2(t1.y - cy, t1.x - cx);
  const a2 = Math.atan2(t2.y - cy, t2.x - cx);
  let span = a1 - a2;
  if (span < 0) span += 2 * Math.PI;
  const large = span > Math.PI ? 1 : 0;
  const n = (v: number) => v.toFixed(2);
  // on a short box the right join runs low: the corner under it gives way
  const low = Math.min(R, Math.max(0, B - f2.y));
  const below = `L${Rt},${n(B - low)} A${low},${low} 0 0 1 ${n(Rt - low)},${B} L${L + R},${B} A${R},${R} 0 0 1 ${L},${B - R} L${L},${T + R} A${R},${R} 0 0 1 ${L + R},${T}`;
  return (
    `M${L + R},${T} L${n(f1.x)},${T} A${f},${f} 0 0 1 ${n(t1.x)},${n(t1.y)} ` +
    `A${r},${r} 0 ${large} 0 ${n(t2.x)},${n(t2.y)} A${f},${f} 0 0 1 ${Rt},${n(f2.y)} ${below} Z`
  );
}

/// The bell's box: the outline drawn to the button's size.
function BellBox({ notched }: { notched: boolean }) {
  const ref = useRef<SVGSVGElement>(null);
  const [size, setSize] = useState<{ w: number; h: number } | null>(null);
  useEffect(() => {
    const el = ref.current?.parentElement;
    if (!el) return;
    const ro = new ResizeObserver(() => setSize({ w: el.offsetWidth, h: el.offsetHeight }));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return (
    <svg ref={ref} className="bell-box" aria-hidden="true" width={size?.w ?? 0} height={size?.h ?? 0}>
      {size && <path d={bellPath(size.w, size.h, notched)} />}
    </svg>
  );
}

/// The bell in the header: an unread count, and a panel of every notice
/// underneath it. Opening the panel marks them read.
export function NotificationBell() {
  const notices = useNotices();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const unread = notices.filter((n) => !n.read).length;

  useEffect(() => {
    if (!open) return;
    markAllRead();
    const close = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("mousedown", close);
      document.removeEventListener("keydown", key);
    };
  }, [open, notices.length]);

  return (
    <div className="bell" ref={root}>
      <button
        onClick={() => setOpen((v) => !v)}
        aria-label={unread ? `${unread} unread notifications` : "notifications"}
        aria-expanded={open}
        title="notifications"
      >
        <BellBox notched={unread > 0} />
        <BellIcon />
        {unread > 0 && <span className={"badge" + (unread > 99 ? " many" : "")}>{unread > 99 ? "99+" : unread}</span>}
      </button>
      {open && (
        <div className="notice-panel" role="dialog" aria-label="notifications">
          <div className="panel-head">
            <span>notifications</span>
            <span className="spacer" />
            {notices.length > 0 && (
              <button className="small link" onClick={clearAll}>
                clear all
              </button>
            )}
          </div>
          {notices.length === 0 ? (
            <p className="notice-empty">nothing to see. new notices land here.</p>
          ) : (
            notices.map((n) => (
              <div className={"notice " + n.kind + (n.read ? "" : " unread")} key={n.id}>
                <span className="dot" />
                <div className="notice-main">
                  <div className="title">
                    <RichText text={n.title} />
                  </div>
                  {n.body && (
                    <div className="body">
                      <RichText text={n.body} />
                    </div>
                  )}
                  <div className="when">
                    {ago(n.created_ms)}
                    {n.action && (
                      <>
                        {" · "}
                        <button
                          className="link-text"
                          onClick={() => {
                            n.action?.run();
                            setOpen(false);
                          }}
                        >
                          {n.action.label}
                        </button>
                      </>
                    )}
                  </div>
                </div>
                <button className="small icon" onClick={() => dismiss(n.id)} title="dismiss" aria-label="dismiss">
                  ×
                </button>
              </div>
            ))
          )}
        </div>
      )}
    </div>
  );
}

/// Toast cards for notices whose toast is still on screen. A temporary
/// toast has a timer bar; hovering pauses it.
export function NoticeToasts() {
  const notices = useNotices();
  const shown = notices.filter((n) => n.toast).slice(0, 5);
  return (
    <>
      {shown.map((n) => (
        <NoticeToast key={n.id} notice={n} />
      ))}
    </>
  );
}

/// Under the toasts while any of them stays until dismissed: one click
/// instead of one per card.
export function DismissAllToasts() {
  const n = usePermanentToasts();
  if (n === 0) return null;
  return (
    <button className="small toasts-clear" onClick={clearToasts} title="take every finished toast off the screen; notices stay in the bell's panel">
      dismiss all
    </button>
  );
}

function NoticeToast({ notice: n }: { notice: Notice }) {
  return (
    <section className={"toast toast-notice " + n.kind} role="status" style={n.ttl_ms ? ({ "--ttl": `${n.ttl_ms}ms` } as CSSProperties) : undefined}>
      <div className="toast-head">
        <strong className="toast-title">
          <RichText text={n.title} />
        </strong>
        <span className="spacer" />
        {n.action && (
          <button
            className="small"
            onClick={() => {
              n.action?.run();
              hideToast(n.id);
            }}
          >
            {n.action.label}
          </button>
        )}
        <button className="small icon" onClick={() => hideToast(n.id)} title="dismiss" aria-label="dismiss">
          ×
        </button>
      </div>
      {n.body && (
        <p className="toast-line">
          <RichText text={n.body} />
        </p>
      )}
      {n.ttl_ms && (
        <div className="toast-timer" aria-hidden>
          <i onAnimationEnd={() => hideToast(n.id)} />
        </div>
      )}
    </section>
  );
}
