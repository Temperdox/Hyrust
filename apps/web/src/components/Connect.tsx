import { useEffect, useState } from "react";
import ConnectGround from "./ConnectGround";
import { ApiError, Client, type Connection } from "../api/client";

/// Connect with an access key (agents, scripts, the owner's first key), or
/// sign in to an account. Either way the app ends up holding one credential:
/// the key, or the session token signing in returns.
export default function Connect({ onConnected }: { onConnected: (c: Connection) => void }) {
  const [server, setServer] = useState(window.location.origin);
  const [mode, setMode] = useState<"account" | "key">(() => {
    try {
      return (localStorage.getItem("hyrust.connect-mode") as "account" | "key") || "key";
    } catch {
      return "key";
    }
  });
  const [key, setKey] = useState("");
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sso, setSso] = useState<{ enabled: boolean; label?: string } | null>(null);

  // Offer single sign-on when this server has it.
  useEffect(() => {
    new Client({ server: server.trim(), key: "" })
      .authConfig()
      .then((c) => setSso(c.oidc?.enabled ? c.oidc : null))
      .catch(() => setSso(null));
  }, [server]);

  const pick = (m: "account" | "key") => {
    setMode(m);
    setError(null);
    try {
      localStorage.setItem("hyrust.connect-mode", m);
    } catch {
      // only a convenience
    }
  };

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    const target = server.trim();
    try {
      let credential = key.trim();
      if (mode === "account") {
        const r = await new Client({ server: target, key: "" }).login(name.trim(), password);
        credential = r.token;
      }
      const conn: Connection = { server: target, key: credential };
      const client = new Client(conn);
      const v = await client.version();
      const who = await client.verify();
      if (who.permissions.length === 0) {
        setError(`connected to Hyrust ${v.hyrust_version}, but this ${mode === "account" ? "account" : "key"} has no permissions`);
        return;
      }
      onConnected(conn);
    } catch (err) {
      if (err instanceof ApiError) setError(err.blocked ? err.message : `${err.status}: ${err.message}`);
      else setError(`could not reach ${target}: ${(err as Error).message}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="connect">
      <ConnectGround />
      <form onSubmit={submit}>
        <h1>Hyrust</h1>
        <div className="connect-modes">
          <button type="button" className={mode === "account" ? "active" : ""} onClick={() => pick("account")}>
            account
          </button>
          <button type="button" className={mode === "key" ? "active" : ""} onClick={() => pick("key")}>
            access key
          </button>
        </div>
        <label>
          Server
          <input value={server} onChange={(e) => setServer(e.target.value)} placeholder="http://nas:8787" />
        </label>
        {mode === "account" ? (
          <>
            <label>
              Name
              <input value={name} onChange={(e) => setName(e.target.value)} autoComplete="username" />
            </label>
            <label>
              Password
              <input value={password} onChange={(e) => setPassword(e.target.value)} type="password" autoComplete="current-password" />
            </label>
          </>
        ) : (
          <label>
            Access key
            <input
              value={key}
              onChange={(e) => setKey(e.target.value)}
              placeholder="leave empty if the daemon runs with --no-auth"
              type="password"
              autoComplete="off"
            />
          </label>
        )}
        {error && <p className="error">{error}</p>}
        <button type="submit" disabled={busy || (mode === "account" && (!name.trim() || !password))}>
          {busy ? "Connecting…" : mode === "account" ? "Sign in" : "Connect"}
        </button>
        {mode === "account" && sso && server.trim() === window.location.origin && (
          <a className="sso-button" href="/api/v1/auth/oidc/start?return=/">
            {sso.label || "Sign in with SSO"}
          </a>
        )}
      </form>
    </div>
  );
}
