import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { BlockInfo } from "../api/bindings/BlockInfo";
import type { BlockKind } from "../api/bindings/BlockKind";
import type { Blocked } from "../api/bindings/Blocked";
import type { NewBlock } from "../api/bindings/NewBlock";
import { useClient } from "../api/context";
import Select from "./Select";

/// Kicks and bans: the dialog that makes one, the card that lists them,
/// and the screen somebody kept out is shown.

/// The time now, ticking, for countdowns.
export function useNow(everyMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), everyMs);
    return () => window.clearInterval(t);
  }, [everyMs]);
  return now;
}

const unit = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;

/// "2 days 3 hours", "4 minutes 10 seconds".
export function timeLeft(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  if (d) return h ? `${unit(d, "day")} ${unit(h, "hour")}` : unit(d, "day");
  if (h) return m ? `${unit(h, "hour")} ${unit(m, "minute")}` : unit(h, "hour");
  if (m) return `${unit(m, "minute")} ${unit(s % 60, "second")}`;
  return unit(s, "second");
}

const DURATIONS: [string, number | null][] = [
  ["15 minutes", 15],
  ["1 hour", 60],
  ["1 day", 1440],
  ["1 week", 10080],
  ["30 days", 43200],
  ["for good", null],
];

/// Kick or ban an account, or (with no account) block addresses.
export function BlockDialog({
  user,
  kind: firstKind,
  canAddresses,
  onCancel,
  onSubmit,
}: {
  user: { id: number; name: string } | null;
  kind: BlockKind;
  /// Admins and the owner may name addresses.
  canAddresses: boolean;
  onCancel: () => void;
  onSubmit: (b: NewBlock) => void;
}) {
  const client = useClient();
  const [kind, setKind] = useState<BlockKind>(firstKind);
  const [minutes, setMinutes] = useState<number | null>(firstKind === "kick" ? 60 : null);
  const [custom, setCustom] = useState("");
  const [customUnit, setCustomUnit] = useState(60);
  const [reason, setReason] = useState("");
  const [withAddresses, setWithAddresses] = useState(false);
  const [extra, setExtra] = useState("");
  const seen = useQuery({
    queryKey: ["user-addresses", user?.id],
    queryFn: () => client.userAddresses(user!.id),
    enabled: canAddresses && user !== null,
  });
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
      }
    }
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onCancel]);

  const customMinutes = custom.trim() === "" ? null : Math.max(1, Math.round(Number(custom) * customUnit));
  const useCustom = custom.trim() !== "";
  const addresses = extra
    .split(/[\s,]+/)
    .map((a) => a.trim())
    .filter(Boolean);
  const nothing = user === null && addresses.length === 0;
  const bad = useCustom && !Number.isFinite(customMinutes);
  const title = user ? `${kind} ${user.name}` : "block an address";
  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && onCancel()}>
      <div className="dialog block-dialog" role="dialog" aria-label={title}>
        <div className="dialog-head">
          <strong>{title}</strong>
        </div>
        <div className="connect-modes block-kind">
          <button type="button" className={kind === "kick" ? "active" : ""} onClick={() => setKind("kick")}>
            kick
          </button>
          <button type="button" className={kind === "ban" ? "active" : ""} onClick={() => setKind("ban")}>
            ban
          </button>
        </div>
        <p className="muted small-note">
          {user ? "Signs them out everywhere now and keeps them out" : "Keeps anyone at these addresses out"} until the time is up or you lift it. They are told they were{" "}
          {kind === "kick" ? "kicked" : "banned"}, why, and how long is left.
        </p>
        <div className="block-field">
          <span className="block-label">how long</span>
          <div className="block-durations">
            {DURATIONS.map(([label, m]) => (
              <button
                key={label}
                type="button"
                className={"chip" + (!useCustom && minutes === m ? " active" : "")}
                onClick={() => {
                  setMinutes(m);
                  setCustom("");
                }}
              >
                {label}
              </button>
            ))}
            <span className="block-custom">
              <input type="number" min={1} value={custom} onChange={(e) => setCustom(e.target.value)} placeholder="other" aria-label="another length of time" />
              <Select value={customUnit} onChange={(e) => setCustomUnit(Number(e.target.value))} aria-label="unit">
                <option value={1}>minutes</option>
                <option value={60}>hours</option>
                <option value={1440}>days</option>
              </Select>
            </span>
          </div>
        </div>
        <label className="block-field">
          <span className="block-label">reason (they see this)</span>
          <textarea value={reason} onChange={(e) => setReason(e.target.value)} rows={2} maxLength={500} placeholder="what they did" autoFocus />
        </label>
        {canAddresses && (
          <div className="block-field">
            <span className="block-label">addresses</span>
            {user && (
              <label className="inline">
                <input type="checkbox" checked={withAddresses} onChange={(e) => setWithAddresses(e.target.checked)} />
                <span>
                  also block the addresses they connected from lately
                  <span className="muted small-note block-seen">
                    {seen.data === undefined ? "" : seen.data.length === 0 ? " (none noted yet)" : ` (${seen.data.join(", ")})`}
                  </span>
                </span>
              </label>
            )}
            <input value={extra} onChange={(e) => setExtra(e.target.value)} placeholder={user ? "more addresses or ranges, e.g. 203.0.113.0/24" : "an address or a range, e.g. 203.0.113.7 or 203.0.113.0/24"} />
            <p className="muted small-note">
              An address block stops everyone at that address, signed in or not. Your own address and this computer's are never blocked. Behind a reverse proxy, list it
              under trusted proxies first, or every visitor shares its address.
            </p>
          </div>
        )}
        <div className="dialog-actions">
          <span className="spacer" />
          <button onClick={onCancel}>cancel</button>
          <button
            className="danger"
            disabled={nothing || bad}
            onClick={() =>
              onSubmit({
                kind,
                user: user?.id ?? null,
                addresses,
                with_addresses: withAddresses,
                minutes: useCustom ? customMinutes : minutes,
                reason: reason.trim(),
              })
            }
          >
            {kind}
          </button>
        </div>
      </div>
    </div>
  );
}

/// The card listing who is kept out, with the time left and "lift".
export function BlocksCard({
  blocks,
  canAddresses,
  onBlockAddress,
  onLift,
}: {
  blocks: BlockInfo[];
  canAddresses: boolean;
  onBlockAddress: () => void;
  onLift: (b: BlockInfo) => void;
}) {
  const now = useNow();
  const [past, setPast] = useState(false);
  const live = (b: BlockInfo) => b.active && (b.until_ms === null || b.until_ms > now);
  const active = blocks.filter(live);
  const over = blocks.filter((b) => !live(b));
  const row = (b: BlockInfo) => {
    const on = live(b);
    const who = b.user_name ?? b.addresses.join(", ");
    return (
      <li key={b.id} className={"key-row block-row" + (on ? "" : " disabled")}>
        <div className="key-head">
          <span className={"chip" + (on ? " warn" : " muted")}>{b.kind === "kick" ? "kicked" : "banned"}</span>
          <b>{who}</b>
          {b.user_name && b.addresses.length > 0 && <span className="muted small-note">+ {b.addresses.join(", ")}</span>}
          <span className="spacer" />
          {on ? (
            <>
              <span className="block-left">{b.until_ms === null ? "for good" : `${timeLeft(b.until_ms - now)} left`}</span>
              <button className="small" onClick={() => onLift(b)}>
                lift
              </button>
            </>
          ) : (
            <span className="muted small-note">{b.lifted_ms ? `lifted by ${b.lifted_by ?? "someone"}` : "ran out"}</span>
          )}
        </div>
        <div className="muted small-note block-why">
          by {b.by} on {new Date(b.created_ms).toLocaleString()}
          {b.reason ? ` · ${b.reason}` : " · no reason given"}
        </div>
      </li>
    );
  };
  return (
    <section className={"card keys-list"}>
      <div className="section-head">
        <h3>kicked and banned</h3>
        <span className="muted">{active.length}</span>
        <span className="spacer" />
        {canAddresses && (
          <button className="small" onClick={onBlockAddress}>
            block an address
          </button>
        )}
      </div>
      {active.length === 0 && <p className="muted keys-empty">nobody is kept out</p>}
      <ul className="key-rows">{active.map(row)}</ul>
      {over.length > 0 && (
        <>
          <button className="small link block-past" onClick={() => setPast(!past)}>
            {past ? "hide" : "show"} {over.length} past
          </button>
          {past && <ul className="key-rows">{over.map(row)}</ul>}
        </>
      )}
    </section>
  );
}

/// What somebody who is kicked or banned sees in place of the app.
export function BlockedScreen({ blocked, onRetry }: { blocked: Blocked; onRetry: () => void }) {
  const now = useNow();
  const left = blocked.until_ms === null ? null : blocked.until_ms - now;
  useEffect(() => {
    if (left !== null && left <= 0) onRetry();
  }, [left, onRetry]);
  return (
    <div className="connect">
      <div className="blocked-card" role="alert">
        <h1>{blocked.kind === "kick" ? "Kicked" : "Banned"}</h1>
        <p>{blocked.kind === "kick" ? "You have been kicked from this Hyrust." : "You are banned from this Hyrust."}</p>
        {blocked.reason && (
          <div className="blocked-fact">
            <span>reason</span>
            <p>{blocked.reason}</p>
          </div>
        )}
        <div className="blocked-fact">
          <span>time left</span>
          <b>{left === null ? "This does not run out." : timeLeft(left)}</b>
        </div>
        <button onClick={onRetry}>try again</button>
      </div>
    </div>
  );
}
