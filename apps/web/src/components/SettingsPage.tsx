import ListInput from "./ListInput";
import Select from "./Select";
import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { DomainCookie } from "../api/bindings/DomainCookie";
import type { NetworkRoute } from "../api/bindings/NetworkRoute";
import type { NetworkSettings } from "../api/bindings/NetworkSettings";
import type { RouteTest } from "../api/bindings/RouteTest";
import type { SolverTest } from "../api/bindings/SolverTest";
import { useClient } from "../api/context";
import { BackdropCard } from "./Backdrop";
import ConfirmDialog from "./ConfirmDialog";
import { SECRET_FIELD } from "./secretField";
import Slider from "./Slider";
import TagPatternBox from "./TagPatternBox";
import {
  addStreamProfile,
  cleanPatterns,
  deleteStreamProfile,
  saveStreamProfile,
  setStreamMode,
  setStreamProfileInUse,
  useStreamMode,
  type StreamProfile,
} from "../state/streamMode";
import { formatSize } from "./tags";
import { LibraryCard } from "./LibrarySetup";
import TagListInput from "./TagListInput";

/// "8 GB", "512 MB" from a byte count (null: not set).
function gb(bytes: bigint | number | null | undefined): string {
  if (bytes == null) return "no cap";
  const n = Number(bytes);
  return n >= 2 ** 30 ? `${(n / 2 ** 30).toFixed(n % 2 ** 30 === 0 ? 0 : 1)} GB` : `${Math.round(n / 2 ** 20)} MB`;
}

/// Settings: network routes (which proxy requests leave through), the
/// FlareSolverr address, per-domain headers and per-domain login cookies,
/// plus how the companion browser extension sends cookies. Everything is
/// stored in the library and applied by the daemon at once.
export default function SettingsPage({ active, onStatus }: { active: boolean; onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const net = useQuery({ queryKey: ["network"], queryFn: () => client.network(), enabled: active });
  const [draft, setDraft] = useState<NetworkSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [tests, setTests] = useState<Record<string, RouteTest | "running">>({});
  const [solver, setSolver] = useState<SolverTest | "running" | null>(null);

  // The draft follows the server until the user edits it.
  const dirty = useMemo(() => draft !== null && net.data !== undefined && JSON.stringify(draft) !== JSON.stringify(net.data.settings), [draft, net.data]);
  useEffect(() => {
    if (net.data && !dirty) setDraft(net.data.settings);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [net.data]);

  useEffect(() => {
    if (!active) return;
    const n = net.data?.settings.routes.length ?? 0;
    const c = net.data?.cookies.length ?? 0;
    onStatus(`settings · ${n} route${n === 1 ? "" : "s"} · ${c} cookie${c === 1 ? "" : "s"}${dirty ? " · unsaved changes" : ""}`);
  }, [active, net.data, dirty, onStatus]);

  const save = useMutation({
    mutationFn: (s: NetworkSettings) => client.setNetwork(s),
    onSuccess: (s) => {
      setDraft(s);
      setError(null);
      setNotice("saved and applied");
      void qc.invalidateQueries({ queryKey: ["network"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  const testRoute = useMutation({
    mutationFn: (name: string) => client.testRoute(name),
    onMutate: (name) => setTests((t) => ({ ...t, [name]: "running" })),
    onSuccess: (r) => setTests((t) => ({ ...t, [r.route]: r })),
    onError: (e, name) =>
      setTests((t) => ({ ...t, [name]: { route: name, ok: false, ip: null, country: null, city: null, elapsed_ms: 0, error: (e as Error).message } })),
  });
  const testSolver = useMutation({
    mutationFn: () => client.testSolver(),
    onMutate: () => setSolver("running"),
    onSuccess: (r) => setSolver(r),
    onError: (e) => setSolver({ ok: false, version: null, elapsed_ms: 0, error: (e as Error).message }),
  });
  const putCookies = useMutation({
    mutationFn: (cookies: DomainCookie[]) => client.putCookies({ cookies, replace_domains: false }),
    onSuccess: () => {
      setError(null);
      setNotice("cookies stored and applied");
      void qc.invalidateQueries({ queryKey: ["network"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  const deleteCookies = useMutation({
    mutationFn: ({ domain, name }: { domain: string; name?: string }) => client.deleteCookies(domain, name),
    onSuccess: () => void qc.invalidateQueries({ queryKey: ["network"] }),
    onError: (e) => setError((e as Error).message),
  });

  const d = draft;
  const patch = (p: Partial<NetworkSettings>) => setDraft((s) => (s ? { ...s, ...p } : s));
  const setRoute = (i: number, p: Partial<NetworkRoute>) => patch({ routes: d!.routes.map((r, j) => (j === i ? { ...r, ...p } : r)) });

  if (!d) return <div className="settings-page">{net.error ? <p className="error">{(net.error as Error).message}</p> : <p className="muted">loading…</p>}</div>;

  return (
    <div className="settings-page">
      <div className="settings-main-col">
      <div className="settings-main">
        <LibraryCard />
        <StreamModeCard />
        <BackdropCard />
        <section className="card">
          <div className="card-head">
            <h3>network routes</h3>
            <span className="spacer" />
            <button
              className="small"
              onClick={() => patch({ routes: [...d.routes, { name: "", proxy: "", domains: [], note: "", solver_proxy: "", expect_country: "" }] })}
            >
              add route
            </button>
          </div>
          <p className="muted small-note">
            A route is a proxy that requests leave through, and the domains it serves by default. Jobs and subscriptions can name a route outright. With Hyrust
            on the host, a gluetun container is reached at its published port (<code>http://127.0.0.1:8889</code>); with Hyrust in a container on the same
            Docker network, by name (<code>http://vpn-proxy:8888</code>). Schemes: http, https, socks5, socks5h. With a desktop VPN app that tunnels the whole
            machine (Bitdefender, Proton, Mullvad, …) leave the proxy empty and set the expected exit country: the route then goes out through the VPN and
            refuses to run when the VPN is off.
          </p>
          {d.routes.length === 0 && (
            <p className="muted">
              no routes: every request goes direct{net.data?.config_proxy ? ` through the proxy in hyrust.toml (${net.data.config_proxy})` : ""}.
            </p>
          )}
          {d.routes.map((r, i) => {
            const t = tests[r.name];
            return (
              <div className="route-row" key={i}>
                <label>
                  name
                  <input value={r.name} onChange={(e) => setRoute(i, { name: e.target.value })} placeholder="jp" />
                </label>
                <label>
                  proxy url
                  <input value={r.proxy} onChange={(e) => setRoute(i, { proxy: e.target.value })} placeholder="http://127.0.0.1:8889" spellCheck={false} />
                </label>
                <label>
                  domains, comma separated
                  <ListInput value={r.domains} onChange={(domains) => setRoute(i, { domains })} placeholder="pixiv.net, pximg.net" />
                </label>
                <label>
                  note
                  <input value={r.note} onChange={(e) => setRoute(i, { note: e.target.value })} placeholder="vpn-proxy, an exit in another country" />
                </label>
                <label>
                  expected exit country (optional)
                  <input
                    value={r.expect_country}
                    onChange={(e) => setRoute(i, { expect_country: e.target.value })}
                    placeholder="JP"
                    maxLength={2}
                    title="two-letter code; jobs on this route refuse to start when the exit is elsewhere, so a VPN that is off cannot leak"
                  />
                </label>
                <label>
                  proxy url as FlareSolverr sees it (optional)
                  <input
                    value={r.solver_proxy}
                    onChange={(e) => setRoute(i, { solver_proxy: e.target.value })}
                    placeholder="http://vpn-proxy:8888"
                    spellCheck={false}
                  />
                </label>
                <div className="route-actions">
                  <button
                    className="small"
                    disabled={dirty || !r.name}
                    title={dirty ? "save first" : "fetch a geolocation page through this route"}
                    onClick={() => testRoute.mutate(r.name)}
                  >
                    test
                  </button>
                  <TestResult
                    test={t}
                    detail={(t) => `${t.ip ?? "?"} · ${[t.city, t.country].filter(Boolean).join(", ") || "unknown place"}`}
                  />
                  <span className="spacer" />
                  <button className="small danger" onClick={() => patch({ routes: d.routes.filter((_, j) => j !== i) })}>
                    remove
                  </button>
                </div>
              </div>
            );
          })}
          <div className="settings-row">
            <label>
              default route for other domains
              <Select value={d.default_route} onChange={(e) => patch({ default_route: e.target.value })}>
                <option value="">direct{net.data?.config_proxy ? ` (hyrust.toml proxy ${net.data.config_proxy})` : ""}</option>
                {d.routes
                  .filter((r) => r.name.trim())
                  .map((r) => (
                    <option key={r.name} value={r.name.trim()}>
                      {r.name.trim()}
                    </option>
                  ))}
              </Select>
            </label>
            <div className="route-actions">
              <button className="small" onClick={() => testRoute.mutate("base")} title="test the direct connection (or the hyrust.toml proxy)">
                test direct
              </button>
              <TestResult
                test={tests.base}
                detail={(t) => `${t.ip ?? "?"} · ${[t.city, t.country].filter(Boolean).join(", ") || "unknown place"}`}
              />
            </div>
          </div>
        </section>

        <section className="card">
          <div className="card-head">
            <h3>FlareSolverr</h3>
          </div>
          <p className="muted small-note">
            Solves Cloudflare challenges. When a site answers with a challenge, the daemon asks FlareSolverr to pass it through the same route (the route's
            solver proxy, or its proxy url), keeps the clearance cookies and user agent for that domain and retries. Leave empty to turn it off.
          </p>
          {(net.data?.solved_hosts.length ?? 0) > 0 && (
            <p className="muted small-note">
              challenges passed:{" "}
              {net.data!.solved_hosts.map((h) => `${h.host} (${h.age_secs < 120 ? `${h.age_secs}s` : `${Math.round(h.age_secs / 60)}m`} ago)`).join(", ")}
            </p>
          )}
          <div className="settings-row">
            <label>
              FlareSolverr url
              <input
                value={d.flaresolverr_url}
                onChange={(e) => patch({ flaresolverr_url: e.target.value })}
                placeholder="http://flaresolverr:8191"
                spellCheck={false}
              />
            </label>
            <div className="route-actions">
              <button
                className="small"
                disabled={dirty || !d.flaresolverr_url.trim()}
                title={dirty ? "save first" : "ask FlareSolverr for its version"}
                onClick={() => testSolver.mutate()}
              >
                test
              </button>
              <TestResult test={solver} detail={(t) => `FlareSolverr ${t.version ?? ""}`.trim()} />
            </div>
          </div>
        </section>

        <section className="card">
          <div className="card-head">
            <h3>rate limits</h3>
            <span className="spacer" />
            <button className="small" onClick={() => patch({ limits: [...d.limits, { domain: "", min_delay_ms: 3000, concurrency: 1, bytes_per_day: null }] })}>
              add limit
            </button>
          </div>
          <p className="muted small-note">
            How hard a site may be hit: the gap between requests, how many run at once, and how much it may send in a rolling day. Built in, so they hold
            whatever else is set: {net.data?.builtin_limits.map((l) => `${l.domain} ${l.min_delay_ms / 1000}s`).join(", ")}; everything else{" "}
            {net.data
              ? `${net.data.default_limit.min_delay_ms / 1000}s, ${net.data.default_limit.concurrency} at once, ${gb(net.data.default_limit.bytes_per_day)} a day per domain, ${gb(net.data.global_bytes_per_day)} a day in all`
              : ""}
            . Each subscription gets{" "}
            {net.data
              ? `${Number(net.data.subscription_requests_per_day).toLocaleString()} requests and ${gb(net.data.subscription_bytes_per_day)}`
              : "its share"}{" "}
            a day and leaves the rest for its next check. A limit here overrides the built-in one for its domain; an empty day cap means the general one.
          </p>
          {d.limits.map((l, i) => (
            <div className="limit-row" key={i}>
              <input
                value={l.domain}
                placeholder="pixiv.net"
                spellCheck={false}
                onChange={(e) => patch({ limits: d.limits.map((x, j) => (j === i ? { ...x, domain: e.target.value } : x)) })}
              />
              <label className="inline">
                gap (ms)
                <input
                  type="number"
                  min={0}
                  step={100}
                  value={l.min_delay_ms}
                  onChange={(e) => patch({ limits: d.limits.map((x, j) => (j === i ? { ...x, min_delay_ms: Number(e.target.value) } : x)) })}
                />
              </label>
              <label className="inline">
                at once
                <input
                  type="number"
                  min={1}
                  max={16}
                  value={l.concurrency}
                  onChange={(e) => patch({ limits: d.limits.map((x, j) => (j === i ? { ...x, concurrency: Number(e.target.value) } : x)) })}
                />
              </label>
              <label className="inline">
                GB a day
                <input
                  type="number"
                  min={0}
                  step={0.5}
                  placeholder="default"
                  value={l.bytes_per_day == null ? "" : Number(l.bytes_per_day) / 2 ** 30}
                  onChange={(e) =>
                    patch({
                      limits: d.limits.map((x, j) =>
                        j === i ? { ...x, bytes_per_day: e.target.value === "" ? null : Math.round(Number(e.target.value) * 2 ** 30) } : x,
                      ),
                    })
                  }
                />
              </label>
              <button className="small danger" onClick={() => patch({ limits: d.limits.filter((_, j) => j !== i) })}>
                remove
              </button>
            </div>
          ))}
          {net.data && net.data.usage.length > 0 && (
            <div className="usage-table">
              <div className="usage-head">
                <span>last 24 hours</span>
                <span>requests</span>
                <span>data</span>
              </div>
              {net.data.usage.map((u) => (
                <div className="usage-row" key={u.context}>
                  <span className="mono">{u.context}</span>
                  <span>
                    {Number(u.requests).toLocaleString()}
                    {u.max_requests != null ? <span className="muted"> / {Number(u.max_requests).toLocaleString()}</span> : null}
                  </span>
                  <span>
                    {formatSize(Number(u.bytes))}
                    {u.max_bytes != null ? <span className="muted"> / {gb(u.max_bytes)}</span> : null}
                  </span>
                  <i className="usage-bar" style={{ width: `${u.max_bytes ? Math.min(100, (Number(u.bytes) / Number(u.max_bytes)) * 100) : 0}%` }} />
                </div>
              ))}
            </div>
          )}
        </section>

        <section className="card">
          <div className="card-head">
            <h3>query parameters</h3>
            <span className="spacer" />
            <button className="small" onClick={() => patch({ params: [...d.params, { domain: "", name: "", value: "" }] })}>
              add parameter
            </button>
          </div>
          <p className="muted small-note">
            Added to the url of every request to the domain: API keys that a site wants in the url. rule34.xxx needs its <code>api_key</code> and{" "}
            <code>user_id</code> (from the account's options page) on <code>api.rule34.xxx</code>. Inkbunny needs a session id as{" "}
            <code>sid</code> on <code>inkbunny.net</code>: turn on "Enable API Access" in the Inkbunny account's settings, open{" "}
            <code>https://inkbunny.net/api_login.php?username=YOUR-NAME&amp;password=YOUR-PASSWORD</code> in a browser, and copy the{" "}
            <code>sid</code> it answers with (it lasts while it is used every few days). e621 leaves some posts out for anyone
            not signed in (a search then finds fewer than the site shows): give it your account as <code>login</code> (your user name) and{" "}
            <code>api_key</code> (account, then "Manage API Access") on <code>e621.net</code>. SauceNAO, which the companion extension's "look up
            image" asks for an image's original, needs an account's <code>api_key</code> on <code>saucenao.com</code>. (FuzzySearch, the
            other lookup, takes its key as a header: <code>x-api-key</code> on <code>api.fuzzysearch.net</code>.)
          </p>
          {d.params.map((p, i) => (
            <div className="header-row" key={i}>
              <input
                value={p.domain}
                placeholder="api.rule34.xxx"
                spellCheck={false}
                onChange={(e) => patch({ params: d.params.map((x, j) => (j === i ? { ...x, domain: e.target.value } : x)) })}
              />
              <input
                value={p.name}
                placeholder="api_key"
                spellCheck={false}
                onChange={(e) => patch({ params: d.params.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)) })}
              />
              <input
                value={p.value}
                placeholder="value"
                spellCheck={false}
                {...SECRET_FIELD}
                onChange={(e) => patch({ params: d.params.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)) })}
              />
              <button className="small danger" onClick={() => patch({ params: d.params.filter((_, j) => j !== i) })}>
                remove
              </button>
              {/* A key copied out of a field that draws dots comes over as the dots. */}
              {/^[•●·*]{4,}$/.test(p.value.trim()) && (
                <span className="error small-note" style={{ gridColumn: "1 / -1" }}>
                  This value is only dots, not the key: it was copied out of a field that draws its text as dots. Paste the key here again, straight from the site.
                </span>
              )}
            </div>
          ))}
        </section>

        <TagRulesCard />

        <section className="card">
          <div className="card-head">
            <h3>headers</h3>
            <span className="spacer" />
            <button className="small" onClick={() => patch({ headers: [...d.headers, { domain: "", name: "", value: "" }] })}>
              add header
            </button>
          </div>
          <p className="muted small-note">
            Sent with every request to the domain and its subdomains. Built-in downloaders add their own (pixiv images need a Referer).
          </p>
          {d.headers.map((h, i) => (
            <div className="header-row" key={i}>
              <input
                value={h.domain}
                placeholder="i.pximg.net"
                spellCheck={false}
                onChange={(e) => patch({ headers: d.headers.map((x, j) => (j === i ? { ...x, domain: e.target.value } : x)) })}
              />
              <input
                value={h.name}
                placeholder="Referer"
                spellCheck={false}
                onChange={(e) => patch({ headers: d.headers.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)) })}
              />
              <input
                value={h.value}
                placeholder="https://www.pixiv.net/"
                spellCheck={false}
                onChange={(e) => patch({ headers: d.headers.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)) })}
              />
              <button className="small danger" onClick={() => patch({ headers: d.headers.filter((_, j) => j !== i) })}>
                remove
              </button>
            </div>
          ))}
        </section>
      </div>

        <div className="settings-save">
          <button className="primary" disabled={!dirty || save.isPending} onClick={() => save.mutate(d)}>
            {save.isPending ? "saving…" : "save and apply"}
          </button>
          <button disabled={!dirty} onClick={() => setDraft(net.data?.settings ?? null)}>
            discard changes
          </button>
          {error && <span className="error">{error}</span>}
          {!error && notice && <span className="muted">{notice}</span>}
        </div>
      </div>

      <aside className="settings-side">
        <CookiesCard
          cookies={net.data?.cookies ?? []}
          pending={putCookies.isPending}
          onAdd={(c) => putCookies.mutate(c)}
          onDelete={(domain, name) => deleteCookies.mutate({ domain, name })}
        />
        <SourceTagsCard active={active} />
        <section className="card">
          <div className="card-head">
            <h3>companion extension</h3>
          </div>
          <p className="muted small-note">
            Sites like pixiv have no API keys: the downloader needs the session cookie of a logged-in browser. The Hyrust companion extension (in the repository
            under <code>extension/</code>) reads the cookies of the domains you choose and sends them here, so a login never has to be pasted by hand. It needs
            this address and an access key with the "cookies, headers and network" permission from the agents &amp; keys page.
          </p>
          <dl className="kv">
            <dt>server</dt>
            <dd>
              <code>{window.location.origin}</code>
            </dd>
            <dt>endpoint</dt>
            <dd>
              <code>POST /api/v1/network/cookies</code>
            </dd>
          </dl>
        </section>
        <section className="card">
          <div className="card-head">
            <h3>daemon</h3>
          </div>
          <dl className="kv">
            <dt>user agent</dt>
            <dd>
              <code>{net.data?.user_agent}</code>
            </dd>
            <dt>hyrust.toml proxy</dt>
            <dd>{net.data?.config_proxy ? <code>{net.data.config_proxy}</code> : <span className="muted">none</span>}</dd>
          </dl>
        </section>
      </aside>
    </div>
  );
}

/// Whether downloads are tagged with their site, and the same for the
/// files already here: found per site first, tagged for the sites ticked.
function SourceTagsCard({ active }: { active: boolean }) {
  const client = useClient();
  const qc = useQueryClient();
  const setting = useQuery({ queryKey: ["source-tags"], queryFn: () => client.sourceTags(), enabled: active });
  const toggle = useMutation({
    mutationFn: (on: boolean) => client.setSourceTags(on),
    onSuccess: (d) => qc.setQueryData(["source-tags"], d),
  });
  const missing = useMutation({ mutationFn: () => client.sourceTagsMissing() });
  const [picked, setPicked] = useState<string[]>([]);
  const apply = useMutation({
    mutationFn: (sites: string[]) => client.applySourceTags(sites),
    onSuccess: () => {
      setPicked([]);
      missing.mutate();
      void qc.invalidateQueries({ queryKey: ["search"] });
    },
  });
  const sites = missing.data?.sites ?? [];
  const count = sites.filter((s) => picked.includes(s.site)).reduce((n, s) => n + s.files, 0);
  const error = toggle.error ?? missing.error ?? apply.error;
  return (
    <section className="card">
      <div className="card-head">
        <h3>source tags</h3>
      </div>
      <label className="inline stream-toggle">
        <input type="checkbox" checked={setting.data?.enabled ?? true} disabled={!setting.data || toggle.isPending} onChange={(e) => toggle.mutate(e.target.checked)} />
        <b>tag each download with its site</b>
        <span className="muted">
          a file read from e621 gets <code>source:e621</code>
        </span>
      </label>
      <p className="muted small-note">
        Files already here can get the tag too. A file that has any <code>source:</code> tag is left alone, and each of the others counts once: for the
        booru when it has a booru&apos;s address (the other sites are the sources the booru names), otherwise for the site most of its addresses are on.
      </p>
      <div className="source-actions">
        <button className="small" disabled={missing.isPending || apply.isPending} onClick={() => missing.mutate()}>
          {missing.isPending ? "looking…" : "find files without their tag"}
        </button>
        {count > 0 && (
          <button className="small primary" disabled={apply.isPending} onClick={() => apply.mutate(picked)}>
            {apply.isPending ? "tagging…" : `tag ${count.toLocaleString()} files`}
          </button>
        )}
      </div>
      {missing.data && sites.length === 0 && <p className="muted small-note">Every file from a known site has its tag.</p>}
      {sites.length > 0 && (
        <div className="source-sites">
          {sites.map((s) => (
            <label key={s.site} className="inline">
              <input
                type="checkbox"
                checked={picked.includes(s.site)}
                onChange={(e) => setPicked((p) => (e.target.checked ? [...p, s.site] : p.filter((x) => x !== s.site)))}
              />
              <code>source:{s.site}</code>
              <span className="muted">{s.files.toLocaleString()} files</span>
            </label>
          ))}
        </div>
      )}
      {apply.data && !apply.isPending && <p className="muted small-note">Tagged {apply.data.files.toLocaleString()} files.</p>}
      {error && <p className="error small-note">{(error as Error).message}</p>}
    </section>
  );
}

function CookiesCard({
  cookies,
  pending,
  onAdd,
  onDelete,
}: {
  cookies: DomainCookie[];
  pending: boolean;
  onAdd: (c: DomainCookie[]) => void;
  onDelete: (domain: string, name?: string) => void;
}) {
  const [domain, setDomain] = useState("");
  const [text, setText] = useState("");
  const parsed = useMemo(() => {
    // "name=value; name2=value2" or one per line, as copied from a browser.
    const out: DomainCookie[] = [];
    for (const part of text.split(/[;\n]/)) {
      const eq = part.indexOf("=");
      if (eq <= 0) continue;
      const name = part.slice(0, eq).trim();
      const value = part.slice(eq + 1).trim();
      if (!name) continue;
      out.push({ domain: domain.trim(), name, value, path: "/", expires_ms: null, secure: true, http_only: false, updated_ms: 0 });
    }
    return out;
  }, [domain, text]);
  const byDomain = useMemo(() => {
    const m = new Map<string, DomainCookie[]>();
    for (const c of cookies) m.set(c.domain, [...(m.get(c.domain) ?? []), c]);
    return [...m.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  }, [cookies]);
  return (
    <section className="card">
      <div className="card-head">
        <h3>site cookies</h3>
      </div>
      <p className="muted small-note">Login cookies sent with requests to each domain. Values are stored in the library and never shown again.</p>
      {byDomain.length === 0 && <p className="muted">no cookies stored</p>}
      {byDomain.map(([dom, list]) => (
        <div className="cookie-domain" key={dom}>
          <div className="cookie-domain-head">
            <strong>{dom}</strong>
            <span className="spacer" />
            <button className="small danger" onClick={() => onDelete(dom)}>
              remove all
            </button>
          </div>
          <ul className="cookie-list">
            {list.map((c) => (
              <li key={c.path + c.name}>
                <code>{c.name}</code> <span className="muted">{c.value}</span>
                <span className="muted small-note">
                  {c.expires_ms ? ` · expires ${new Date(c.expires_ms).toLocaleDateString()}` : " · session"}
                  {c.updated_ms ? ` · set ${new Date(c.updated_ms).toLocaleString()}` : ""}
                </span>
                <button className="link small" onClick={() => onDelete(dom, c.name)}>
                  remove
                </button>
              </li>
            ))}
          </ul>
        </div>
      ))}
      <div className="cookie-add">
        <label>
          domain
          <input value={domain} onChange={(e) => setDomain(e.target.value)} placeholder="pixiv.net" spellCheck={false} />
        </label>
        <label>
          <span>
            cookies, as <code>name=value</code> separated by ; or newlines
          </span>
          <textarea value={text} onChange={(e) => setText(e.target.value)} rows={3} spellCheck={false} placeholder="PHPSESSID=…" />
        </label>
        <button
          className="primary"
          disabled={pending || !domain.trim() || parsed.length === 0}
          onClick={() => {
            onAdd(parsed);
            setText("");
          }}
        >
          {pending ? "storing…" : `store ${parsed.length || ""} cookie${parsed.length === 1 ? "" : "s"}`}
        </button>
      </div>
    </section>
  );
}

/// Tag siblings and parents of one tag service: siblings collapse a tag
/// onto another for display and search, parents add a tag whenever its
/// child is present. Edited as rows and saved whole. A row holds several
/// tags on a side, separated by spaces (a tag's own spaces typed as
/// underscores), and stands for a rule from each tag on the left to each
/// on the right: several tags that all show as one, or several children
/// of one parent, are one row.
type RuleRow = [string[], string[]];

/// Rules as rows: the ones with the same right-hand tag share a row.
function toRows(pairs: [string, string][]): RuleRow[] {
  const rows: RuleRow[] = [];
  for (const [left, right] of pairs) {
    const row = rows.find((r) => r[1][0] === right);
    if (row) row[0].push(left);
    else rows.push([[left], [right]]);
  }
  return rows;
}

function toPairs(rows: RuleRow[]): [string, string][] {
  return rows.flatMap((r) => r[0].flatMap((left) => r[1].map((right): [string, string] => [left, right])));
}
function TagRulesCard() {
  const client = useClient();
  const qc = useQueryClient();
  const services = useQuery({ queryKey: ["services"], queryFn: () => client.services(), staleTime: 60_000 });
  const tagServices = (services.data ?? []).filter((s) => s.kind === "LocalTags" || s.kind === "TagRepository");
  const [service, setService] = useState<string | null>(null);
  const current = service ?? tagServices[0]?.name ?? null;
  const rules = useQuery({ queryKey: ["tag-rules", current], queryFn: () => client.tagRules(current), enabled: current !== null });
  const [siblings, setSiblings] = useState<RuleRow[] | null>(null);
  const [parents, setParents] = useState<RuleRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const savedSib = useMemo(() => toRows(rules.data?.siblings ?? []), [rules.data]);
  const savedPar = useMemo(() => toRows(rules.data?.parents ?? []), [rules.data]);
  const sib = siblings ?? savedSib;
  const par = parents ?? savedPar;
  const dirty = siblings !== null || parents !== null;
  const save = useMutation({
    mutationFn: () => {
      // A tag shows as one other tag, never several.
      const many = sib.find((r) => r[1].length > 1);
      if (many) throw new Error(`a sibling shows as one tag, and "${many[1].map((t) => t.replace(/ /g, "_")).join(" ")}" is ${many[1].length} tags. Put one tag on the right, or use a parent rule to add several.`);
      return client.setTagRules(current, { siblings: toPairs(sib), parents: toPairs(par), sources: rules.data?.sources ?? [] });
    },
    onSuccess: () => {
      setSiblings(null);
      setParents(null);
      setError(null);
      void qc.invalidateQueries({ queryKey: ["tag-rules"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  const pairRows = (pairs: RuleRow[], set: (p: RuleRow[]) => void, left: string, right: string) => (
    <>
      {pairs.map((p, i) => (
        <div className="pair-row" key={i}>
          <TagListInput stored value={p[0]} placeholder={left} onChange={(t) => set(pairs.map((x, j) => (j === i ? [t, x[1]] : x)))} />
          <span className="muted">→</span>
          <TagListInput stored value={p[1]} placeholder={right} onChange={(t) => set(pairs.map((x, j) => (j === i ? [x[0], t] : x)))} />
          <button className="small danger" onClick={() => set(pairs.filter((_, j) => j !== i))}>
            remove
          </button>
        </div>
      ))}
    </>
  );
  return (
    <section className="card">
      <div className="card-head">
        <h3>tag siblings and parents</h3>
        <span className="spacer" />
        <Select
          value={current ?? ""}
          onChange={(e) => {
            setService(e.target.value);
            setSiblings(null);
            setParents(null);
          }}
        >
          {tagServices.map((s) => (
            <option key={s.id} value={s.name}>
              {s.name}
            </option>
          ))}
        </Select>
      </div>
      <p className="muted small-note">
        A sibling shows and searches as another tag: files tagged the left one appear under the right one. A parent is added whenever its child is present.
        Stored tags are never rewritten; the rules apply when tags are shown or searched.
      </p>
      <div className="sub-box">
        <div className="sub-box-head">
          <strong>siblings</strong>
          <span className="count">{toPairs(sib).length}</span>
          <span className="spacer" />
          <button className="small" onClick={() => setSiblings([...sib, [[], []]])}>
            add sibling
          </button>
        </div>
        <div className="sub-box-body">
          {sib.length === 0 && <p className="muted small-note">none</p>}
          {pairRows(sib, setSiblings, "these tags (separate with spaces, use _ inside a tag)", "show as this tag")}
        </div>
      </div>
      <div className="sub-box">
        <div className="sub-box-head">
          <strong>parents</strong>
          <span className="count">{toPairs(par).length}</span>
          <span className="spacer" />
          <button className="small" onClick={() => setParents([...par, [[], []]])}>
            add parent
          </button>
        </div>
        <div className="sub-box-body">
          {par.length === 0 && <p className="muted small-note">none</p>}
          {pairRows(par, setParents, "child tags (separate with spaces, use _ inside a tag)", "also get these tags")}
        </div>
      </div>
      {error && <p className="error">{error}</p>}
      <div className="rules-actions">
        <button className="primary" disabled={!dirty || save.isPending} onClick={() => save.mutate()}>
          save rules
        </button>
        {dirty && (
          <button
            onClick={() => {
              setSiblings(null);
              setParents(null);
            }}
          >
            discard changes
          </button>
        )}
      </div>
    </section>
  );
}

/// Stream mode: blur pictures by tag, or hide files outright, so the app
/// can be shown on a stream. Kept in this browser; the status bar has a
/// quick toggle for the blur.
/// How fast a test answered: green under a second, orange under two, red
/// beyond.
function speedClass(ms: number): string {
  return ms < 1000 ? "fast" : ms < 2000 ? "slow" : "very-slow";
}

/// A route or FlareSolverr test's outcome: "ok" in green or "failed" in red,
/// what it found, and the time it took coloured by speed.
function TestResult<T extends { ok: boolean; elapsed_ms: number; error: string | null }>({
  test,
  detail,
}: {
  test: T | "running" | null | undefined;
  detail: (t: T) => string;
}) {
  if (test === "running") return <span className="muted test-result">testing…</span>;
  if (!test) return <span className="test-result" />;
  if (!test.ok) {
    return (
      <span className="muted test-result">
        <b className="test-fail">failed</b>: {test.error}
      </span>
    );
  }
  return (
    <span className="muted test-result">
      <b className="test-ok">ok</b> · {detail(test)} · <b className={"test-ms " + speedClass(test.elapsed_ms)}>{test.elapsed_ms} ms</b>
    </span>
  );
}

function StreamModeCard() {
  const mode = useStreamMode();
  const [editingId, setEditingId] = useState(() => mode.active[0] ?? mode.profiles[0]!.id);
  const editing = mode.profiles.find((p) => p.id === editingId) ?? mode.profiles[0]!;
  const [deleting, setDeleting] = useState<StreamProfile | null>(null);
  return (
    <section className="card stream-card">
      <div className="card-head">
        <h3>stream mode</h3>
      </div>
      <p className="muted small-note">
        So the app can be shown without showing what is in it. Tags use e621&apos;s search syntax, with underscores for the spaces inside a tag. Each tag on a
        line counts on its own (<code>a b</code> catches files with either); wrap tags in parentheses to need all of them (<code>( a b )</code>). Inside
        brackets, <code>~</code> means or and <code>-</code> means not, and groups nest: <code>( rating:explicit ( ~species:dragon ~species:wolf ) )</code>. At
        the top of a line <code>-tag</code> spares files with that tag. Wildcards work (<code>*</code> everything, <code>species:*</code> a namespace,{" "}
        <code>*dragon*</code> any tag with the word). Kept in this browser only.
      </p>
      <div className="stream-switches">
        <label className="inline stream-toggle">
          <input type="checkbox" checked={mode.enabled} onChange={(e) => setStreamMode({ enabled: e.target.checked })} />
          <b>blur</b>
          <span className="muted">the picture shows blurred: grid, viewer, preview, duplicates</span>
        </label>
        <label className="inline stream-toggle">
          <input type="checkbox" checked={mode.hideEnabled} onChange={(e) => setStreamMode({ hideEnabled: e.target.checked })} />
          <b>hide</b>
          <span className="muted">the file is left out entirely: no cell, no picture</span>
        </label>
        <label className="inline">
          blur strength
          <Slider label="blur strength" min={4} max={60} value={mode.strength} onChange={(v) => setStreamMode({ strength: v })} />
          <span className="muted">{mode.strength}px</span>
        </label>
      </div>
      <div className="stream-profiles-head">
        <b>profiles</b>
        <span className="muted">
          Tick the ones to use: stream mode blurs and hides what any ticked profile lists. Click a name to edit it.
        </span>
      </div>
      <div className="stream-profiles" role="list">
        {mode.profiles.map((p) => (
          <div key={p.id} role="listitem" className={"stream-profile" + (p.id === editing.id ? " editing" : "") + (mode.active.includes(p.id) ? " used" : "")}>
            <input
              type="checkbox"
              checked={mode.active.includes(p.id)}
              aria-label={`use the profile ${p.name}`}
              title="use this profile"
              onChange={(e) => setStreamProfileInUse(p.id, e.target.checked)}
            />
            <button type="button" className="stream-profile-name" onClick={() => setEditingId(p.id)} title="edit this profile">
              {p.name}
            </button>
          </div>
        ))}
        <button type="button" className="small" onClick={() => setEditingId(addStreamProfile())}>
          new profile
        </button>
      </div>
      {mode.active.length === 0 && (
        <p className="error small-note">No profile is ticked: stream mode blurs and hides nothing until one is.</p>
      )}
      <StreamProfileEditor key={editing.id} profile={editing} only={mode.profiles.length === 1} onDelete={() => setDeleting(editing)} />
      {deleting && (
        <ConfirmDialog
          title={`Delete the profile "${deleting.name}"?`}
          body="Its blur and hide lists are deleted with it. This cannot be undone."
          confirmLabel="delete profile"
          onCancel={() => setDeleting(null)}
          onConfirm={() => {
            deleteStreamProfile(deleting.id);
            setDeleting(null);
          }}
        />
      )}
    </section>
  );
}

/// One profile's name and its two lists. Nothing changes until saved.
function StreamProfileEditor({ profile, only, onDelete }: { profile: StreamProfile; only: boolean; onDelete: () => void }) {
  const saved = { name: profile.name, blur: cleanPatterns(profile.blur).join("\n"), hide: cleanPatterns(profile.hide).join("\n") };
  const [name, setName] = useState(saved.name);
  const [blurText, setBlurText] = useState(saved.blur);
  const [hideText, setHideText] = useState(saved.hide);
  const blur = cleanPatterns(blurText.split("\n"));
  const hide = cleanPatterns(hideText.split("\n"));
  const cleanName = name.trim();
  const dirty = cleanName !== saved.name || blur.join("\n") !== saved.blur || hide.join("\n") !== saved.hide;
  return (
    <div className="stream-editor">
      <div className="stream-editor-head">
        <label className="inline">
          profile name
          <input value={name} maxLength={40} spellCheck={false} onChange={(e) => setName(e.target.value)} />
        </label>
        <span className="spacer" />
        <button className="small danger" disabled={only} title={only ? "the last profile stays: there is always one to edit" : undefined} onClick={onDelete}>
          delete profile
        </button>
      </div>
      <div className="stream-lists">
        <div className="stream-list">
          <b>blur these</b>
          <TagPatternBox value={blurText} placeholder="*" onChange={setBlurText} />
        </div>
        <div className="stream-list">
          <b>hide these</b>
          <TagPatternBox value={hideText} placeholder="rating:explicit" onChange={setHideText} />
        </div>
      </div>
      <div className="row">
        <span className="spacer" />
        <button
          disabled={!dirty}
          onClick={() => {
            setName(saved.name);
            setBlurText(saved.blur);
            setHideText(saved.hide);
          }}
        >
          revert
        </button>
        <button className="primary" disabled={!dirty || cleanName === ""} onClick={() => saveStreamProfile({ id: profile.id, name: cleanName, blur, hide })}>
          save profile
        </button>
      </div>
    </div>
  );
}
