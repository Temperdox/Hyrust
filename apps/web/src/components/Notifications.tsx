import { useEffect, useRef, useState, type CSSProperties } from "react";
import { NotchedCount } from "./Notched";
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

/// The bell in the header: an unread count, and a panel of every notice
/// underneath it. Opening the panel marks them read.
export function NotificationBell() {
  const notices = useNotices();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const unread = notices.filter((n) => !n.read).length;

  // While the panel is open everything in it counts as read, including a
  // notice that arrives meanwhile (as the desktop app's panel does).
  useEffect(() => {
    if (open && unread > 0) markAllRead();
  }, [open, unread]);

  useEffect(() => {
    if (!open) return;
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
  }, [open]);

  return (
    <div className="bell" ref={root}>
      <button
        onClick={() => setOpen((v) => !v)}
        aria-label={unread ? `${unread} unread notifications` : "notifications"}
        aria-expanded={open}
        title="notifications"
      >
        <BellIcon />
        <NotchedCount count={unread > 0 ? (unread > 99 ? "99+" : unread) : null} />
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
