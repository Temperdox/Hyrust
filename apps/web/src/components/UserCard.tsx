import { useQuery } from "@tanstack/react-query";
import { useClient } from "../api/context";
import { CogIcon } from "./Icons";

/// The role badge's colour, as the desktop app's: the owner gold, admins
/// rose, moderators teal, users the accent.
const ROLE_COLOUR: Record<string, string> = {
  owner: "#f2b84b",
  admin: "#f06f8f",
  moderator: "#4fc9b0",
  unverified: "var(--muted)",
};

/// Who is here, as the desktop app's top bar shows a person (and as
/// Discord does): a card ringed in the accent gradient, a round picture
/// (the first letter on the gradient) with a dot for the connection, the
/// name in the gradient, the role as a badge, and a cog for settings.
export function UserCard({ live, onSettings }: { live: "live" | "offline" | "connecting"; onSettings: () => void }) {
  const client = useClient();
  const me = useQuery({ queryKey: ["auth-me"], queryFn: () => client.me() });
  if (!me.data) return null;
  const { name, role, kind } = me.data;
  const dot = live === "offline" ? "var(--danger)" : kind === "guest" ? "var(--muted)" : "#2fa36b";
  const line = kind === "key" ? "key" : kind === "local" ? "this computer" : "";
  return (
    <div className="user-card" title={`${name} · ${role}`}>
      <span className="user-pic">
        <span className="user-letter">{[...name][0]?.toUpperCase() ?? "?"}</span>
        <span className="user-dot" style={{ background: dot }} />
      </span>
      <span className="user-words">
        <span className="user-name">{name}</span>
        <span className="user-line">
          <span className="user-role" style={{ "--role": ROLE_COLOUR[role] ?? "var(--accent)" } as React.CSSProperties}>
            {role}
          </span>
          {line && <span className="muted">{line}</span>}
        </span>
      </span>
      <button className="user-cog" onClick={onSettings} title="settings" aria-label="settings">
        <CogIcon />
      </button>
    </div>
  );
}

/// The Hyrust | Booru switch at the top bar's right end: this app, or the
/// booru this server serves (on its own port, on the same host).
export function ViewSwitch() {
  const client = useClient();
  const v = useQuery({ queryKey: ["version"], queryFn: () => client.version(), staleTime: 60_000 });
  const p = useQuery({ queryKey: ["ports"], queryFn: () => client.ports(), staleTime: 60_000 });
  const port = v.data?.booru_port;
  // As the desktop app: the name this page reached the server by first,
  // the booru's public address only when this page itself came through
  // the public address (or there is no port to try).
  const booruUrl = p.data?.booru_url?.trim();
  const publicHere = !!p.data?.hyrust_url && p.data.hyrust_url.trim().replace(/\/+$/, "") === window.location.origin;
  const byName = port ? `${window.location.protocol}//${window.location.hostname}:${port}/` : null;
  const booru = (publicHere && booruUrl) || byName || booruUrl || null;
  return (
    <div className="view-switch" role="group" aria-label="which view">
      <span className="on">Hyrust</span>
      {booru ? (
        <a href={booru} title="open the booru this server serves">
          Booru
        </a>
      ) : (
        <span className="off" title="this server serves no booru">
          Booru
        </span>
      )}
    </div>
  );
}
