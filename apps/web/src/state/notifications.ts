// In-app notifications: a list the bell in the header shows, and toasts
// for the ones worth interrupting with. A temporary notice's toast goes
// away after its time (paused while hovered); a permanent one stays until
// dismissed. Either way the notice remains in the panel until cleared.
//
// Most notices are the daemon's (`GET /notices`): jobs, plugins and
// agents raise them there, so a refresh or another device shows the same
// panel. Those carry `remote` (the daemon's id); reading and dismissing
// them goes back to the daemon through the handlers NoticeSync installs.
// A few are this tab's own (the inbox reminder) and live only here.

import { useSyncExternalStore } from "react";

export type NoticeKind = "info" | "success" | "warn" | "danger";

export interface Notice {
  id: string;
  kind: NoticeKind;
  title: string;
  body?: string;
  created_ms: number;
  /// How long the toast shows, or null for a toast that stays until dismissed.
  ttl_ms: number | null;
  /// Whether the toast is (still) on screen.
  toast: boolean;
  read: boolean;
  action?: { label: string; run: () => void };
  /// The daemon's id for a notice it keeps.
  remote?: number;
  /// The job it reports on. Such a notice is in the panel and on the job's
  /// card in the footer's downloads, and has no toast unless the job failed.
  job?: number;
  /// The daemon's key for it. `site-setup:<site>` is shown as a dialog
  /// with instructions instead of a toast.
  key?: string;
  at_ms?: number;
}

type NewNotice = Omit<Notice, "id" | "created_ms" | "read" | "toast"> & { id?: string; toast?: boolean };

let notices: Notice[] = [];
const listeners = new Set<() => void>();
let counter = 0;

function emit() {
  for (const l of listeners) l();
}

/// Add a notice (replacing one with the same id). Returns its id.
export function notify(n: NewNotice): string {
  const id = n.id ?? `n${++counter}`;
  const notice: Notice = { ...n, id, created_ms: Date.now(), read: false, toast: n.toast ?? true };
  notices = [notice, ...notices.filter((x) => x.id !== id)];
  emit();
  return id;
}

/// What to tell the daemon about its notices.
export interface RemoteHandlers {
  markRead: (ids: number[], all: boolean) => void;
  dismiss: (id: number) => void;
  clear: () => void;
}

let remote: RemoteHandlers | null = null;

export function setRemoteHandlers(h: RemoteHandlers | null) {
  remote = h;
}

/// Replace the daemon's notices with the list it holds now. A toast shows
/// for an unread one whose time has not run out (a permanent one has
/// none); one this tab already took off the screen stays off.
export function setRemote(list: Notice[]) {
  const before = new Map(notices.filter((n) => n.remote != null).map((n) => [n.remote!, n]));
  const now = Date.now();
  const merged = list.map((n) => {
    const old = before.get(n.remote!);
    const live = n.ttl_ms === null || (n.at_ms ?? now) + (n.ttl_ms ?? 0) > now;
    const quiet = (n.job != null && n.kind !== "danger") || !!n.key?.startsWith("site-setup:");
    const toast = !quiet && (old ? old.toast && !n.read : !n.read && live);
    return { ...n, toast };
  });
  const local = notices.filter((n) => n.remote == null);
  notices = [...merged, ...local].sort((a, b) => b.created_ms - a.created_ms);
  emit();
}

/// Take a notice's toast off the screen; it stays in the panel. For the
/// daemon's it counts as read, so it does not come back on a refresh.
export function hideToast(id: string) {
  const n = notices.find((n) => n.id === id);
  notices = notices.map((n) => (n.id === id && n.toast ? { ...n, toast: false, read: n.remote != null ? true : n.read } : n));
  emit();
  if (n?.remote != null && !n.read) remote?.markRead([n.remote], false);
}

/// Mark one notice read, here and for the daemon's on the daemon.
export function markRead(id: string) {
  const n = notices.find((n) => n.id === id);
  if (!n || n.read) return;
  notices = notices.map((x) => (x.id === id ? { ...x, read: true, toast: false } : x));
  emit();
  if (n.remote != null) remote?.markRead([n.remote], false);
}

// The site-setup notice whose dialog was asked for from the panel.
let siteSetupShown: string | null = null;
export function showSiteSetup(id: string | null) {
  if (siteSetupShown === id) return;
  siteSetupShown = id;
  emit();
}
export function useSiteSetupShown(): string | null {
  return useSyncExternalStore(subscribe, () => siteSetupShown);
}

/// Remove a notice everywhere.
export function dismiss(id: string) {
  const n = notices.find((n) => n.id === id);
  notices = notices.filter((n) => n.id !== id);
  emit();
  if (n?.remote != null) remote?.dismiss(n.remote);
}

export function clearAll() {
  const any = notices.some((n) => n.remote != null);
  notices = [];
  emit();
  if (any) remote?.clear();
}

export function markAllRead() {
  if (notices.every((n) => n.read)) return;
  const unread = notices.filter((n) => !n.read && n.remote != null).map((n) => n.remote!);
  notices = notices.map((n) => (n.read ? n : { ...n, read: true }));
  emit();
  if (unread.length > 0) remote?.markRead(unread, true);
}

/// Take every toast that waits to be dismissed off the screen: the notices
/// stay in the panel, read. (Job cards are in the footer's downloads panel.)
export function clearToasts() {
  const unread = notices.filter((n) => n.toast && n.remote != null && !n.read).map((n) => n.remote!);
  notices = notices.map((n) => (n.toast ? { ...n, toast: false, read: n.remote != null ? true : n.read } : n));
  emit();
  if (unread.length > 0) remote?.markRead(unread, false);
}

/// How many toasts on screen stay until dismissed: what "dismiss all" is for.
function permanentToasts(): number {
  return notices.filter((n) => n.toast && n.ttl_ms === null).length;
}

export function usePermanentToasts(): number {
  return useSyncExternalStore(subscribe, permanentToasts);
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

export function useNotices(): Notice[] {
  return useSyncExternalStore(subscribe, () => notices);
}
