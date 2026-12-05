import { useEffect, useMemo, useState } from "react";
import { Client, loadConnection, saveConnection, SESSION_PREFIX, type Connection } from "./api/client";
import { ClientContext } from "./api/context";
import Connect from "./components/Connect";
import Workspace from "./components/Workspace";

export default function App() {
  const [conn, setConn] = useState<Connection | null>(() => loadConnection());
  // One client per connection: a new one each render would restart the event
  // stream and everything keyed on it.
  const client = useMemo(() => (conn ? new Client(conn) : null), [conn]);

  // Back from single sign-on: the session is a cookie on this origin, so
  // connect with no stored credential and let the browser send it.
  useEffect(() => {
    if (conn) return;
    const probe: Connection = { server: window.location.origin, key: "" };
    new Client(probe)
      .me()
      .then((me) => {
        // a session cookie, or the daemon on this computer with auth off
        // (the desktop app's default): nothing to ask for
        if (me.kind === "session" || me.kind === "local") {
          saveConnection(probe);
          setConn(probe);
        }
      })
      .catch(() => undefined);
  }, [conn]);

  if (!conn || !client) {
    return (
      <Connect
        onConnected={(c) => {
          saveConnection(c);
          setConn(c);
        }}
      />
    );
  }

  return (
    <ClientContext.Provider value={client}>
      <Workspace
        onDisconnect={() => {
          // A signed-in session ends on the server too (an empty key may be a
          // single sign-on cookie); a key stays valid. Wait for the sign-out,
          // or the cookie check above would connect straight back.
          const out = conn.key === "" || conn.key.startsWith(SESSION_PREFIX) ? client.logout().catch(() => undefined) : Promise.resolve();
          void out.then(() => {
            saveConnection(null);
            setConn(null);
          });
        }}
      />
    </ClientContext.Provider>
  );
}
