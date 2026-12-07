import { useEffect } from "react";
import { markRead, showSiteSetup, useNotices, useSiteSetupShown } from "../state/notifications";

/// The daemon refused to contact pixiv or fanbox because this connection
/// does not come out in Japan, or no FlareSolverr is set up (it says which
/// in a notice keyed `site-setup:<site>`, and pauses the subscription).
/// This is that notice as a dialog with what to do about each, shown while
/// the notice is unread or when its "how to fix" is pressed.
export default function SiteSetupDialog({ onOpenSettings, onOpenSubscriptions }: { onOpenSettings: () => void; onOpenSubscriptions: () => void }) {
  const notices = useNotices();
  const asked = useSiteSetupShown();
  const all = notices.filter((n) => n.key?.startsWith("site-setup:"));
  const notice = all.find((n) => n.id === asked) ?? all.find((n) => !n.read);
  const close = () => {
    if (notice) markRead(notice.id);
    showSiteSetup(null);
  };
  useEffect(() => {
    if (!notice) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        close();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });
  if (!notice) return null;
  const site = notice.key!.slice("site-setup:".length);
  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="dialog site-setup" role="alertdialog" aria-label={notice.title}>
        <div className="dialog-head">
          <strong>{notice.title}</strong>
          <span className="spacer" />
          <button className="small" onClick={close}>
            close
          </button>
        </div>
        <p className="site-setup-why">{notice.body}</p>
        <div className="site-setup-body">
          <h4>1. Make Hyrust come out in Japan</h4>
          <p className="muted">
            {site} serves accounts and files properly only to connections in Japan. Any one of these does it:
          </p>
          <ul>
            <li>
              <b>A VPN app on this computer.</b> Connect it to a server in Japan. Everything on the computer then goes through Japan while it is on.
            </li>
            <li>
              <b>Split tunnelling, if your VPN has it.</b> Add Hyrust to the apps that use the VPN (the program is <code>hyrustd.exe</code> in Hyrust's
              install folder) and leave the rest of the computer as it is. Some VPNs, Bitdefender VPN among them, also let you choose a location per app: set
              Hyrust's to Japan.
            </li>
            <li>
              <b>A proxy that exits in Japan</b> (a VPN container such as gluetun on a server). In settings, add a network route with the proxy's address, the
              domains <code>pixiv.net</code>, <code>pximg.net</code> and <code>fanbox.cc</code>, and expected country <code>JP</code>. Only those sites then
              use it, and Hyrust checks the exit before every download.
            </li>
          </ul>
          <h4>2. Set up FlareSolverr</h4>
          <p className="muted">
            These sites sit behind a browser check. FlareSolverr is a small free program that passes it for Hyrust. It must reach the internet the same way
            Hyrust does (the same VPN or proxy), or the site will not accept what it brings back.
          </p>
          <ul>
            <li>
              <b>On this computer, with Docker Desktop:</b>
              <pre>docker run -d --name flaresolverr -p 8191:8191 --restart unless-stopped ghcr.io/flaresolverr/flaresolverr:latest</pre>
              then in settings set the FlareSolverr address to <code>http://127.0.0.1:8191</code>.
            </li>
            <li>
              <b>On this computer, without Docker:</b> download the Windows build from FlareSolverr's releases page on GitHub
              (github.com/FlareSolverr/FlareSolverr/releases), unzip it and run <code>flaresolverr.exe</code>; the address is the same,{" "}
              <code>http://127.0.0.1:8191</code>. It has to be running whenever Hyrust downloads from {site}.
            </li>
            <li>
              <b>On a server or NAS:</b> run the same <code>docker run</code> line there and set the address to <code>http://&lt;the server's address&gt;:8191</code>
              . If Hyrust uses a proxy route for these sites, give the route its "solver proxy" in settings so FlareSolverr goes out through the same exit.
            </li>
          </ul>
          <h4>3. Give Hyrust your login</h4>
          <p className="muted">
            {site} only answers a logged-in browser. Log in there in your browser, then send the login cookie to Hyrust with the Hyrust companion extension
            (Firefox, Brave, Opera GX and other Chromium browsers; its zips are on the releases page), or paste it under "site cookies" in settings.
          </p>
          <h4>4. Start it again</h4>
          <p className="muted">
            Use "test" beside the FlareSolverr address in settings, then resume the subscription (or start the download again). Hyrust checks both again
            before it contacts {site}.
          </p>
        </div>
        <div className="dialog-actions">
          <span className="spacer" />
          <button
            onClick={() => {
              close();
              onOpenSubscriptions();
            }}
          >
            open subscriptions
          </button>
          <button
            className="primary"
            onClick={() => {
              close();
              onOpenSettings();
            }}
          >
            open settings
          </button>
        </div>
      </div>
    </div>
  );
}
