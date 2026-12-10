import ListInput from "./ListInput";
import TagListInput from "./TagListInput";
import Select from "./Select";
import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AccessKeyInfo } from "../api/bindings/AccessKeyInfo";
import ConfirmDialog from "./ConfirmDialog";
import type { ContentRule } from "../api/bindings/ContentRule";
import type { TaggingRule } from "../api/bindings/TaggingRule";
import type { Permission } from "../api/bindings/Permission";
import type { Role } from "../api/bindings/Role";
import type { RuleScope } from "../api/bindings/RuleScope";
import { useClient } from "../api/context";

const ROLES: { id: Role; label: string; detail: string }[] = [
  { id: "user", label: "user", detail: "content rules for users apply: a friend, a public viewer" },
  { id: "moderator", label: "moderator", detail: "staff: rules for users do not apply" },
  { id: "admin", label: "admin", detail: "sees everything; only rules naming the key apply" },
];

/// Access keys double as agent identities: every MCP server, script or
/// Hydrus-compatible client holds one key, and the key's permissions bound
/// what it may do. The key itself is shown once, at creation.

export const PERMISSIONS: { id: Permission; label: string; detail: string; mcp?: string }[] = [
  {
    id: "search_for_and_fetch_files",
    label: "search and view files",
    detail: "Search, read tags and details, look at thumbnails and files.",
    mcp: "search_files, get_file, get_thumbnail, get_file_image, tag_summary, autocomplete_tags, library_stats, list_services",
  },
  {
    id: "edit_file_tags",
    label: "edit tags",
    detail: "Add and remove tags on any tag service.",
    mcp: "add_tags, remove_tags, tagging_rules",
  },
  {
    id: "import_and_delete_files",
    label: "import and delete files",
    detail: "Archive, inbox, trash, restore and permanently delete files; queue downloads and gallery searches; read jobs and subscriptions.",
    mcp: "archive_files, inbox_files, trash_files, restore_files, purge_files, discard_files, download_urls, gallery_search, list_downloaders, list_jobs, job_items, list_subscriptions",
  },
  { id: "import_and_edit_urls", label: "edit urls", detail: "Attach and remove known urls (Hydrus API compatibility)." },
  { id: "edit_file_notes", label: "edit notes", detail: "Add and remove notes." },
  { id: "edit_file_ratings", label: "edit ratings", detail: "Set ratings." },
  { id: "edit_file_relationships", label: "edit relationships", detail: "Duplicates and alternates." },
  { id: "edit_file_times", label: "edit times", detail: "Change import and modified times." },
  { id: "manage_pages", label: "manage pages", detail: "Hydrus API page control." },
  {
    id: "manage_cookies_and_headers",
    label: "cookies, headers and network",
    detail: "Network routes, FlareSolverr, per-domain login cookies and headers: the settings page and the companion extension.",
  },
  { id: "manage_database", label: "manage database", detail: "Maintenance such as rebuilding the index. Powerful; agents rarely need it." },
  { id: "manage_popups", label: "manage popups", detail: "Hydrus API compatibility." },
  { id: "commit_pending", label: "commit pending", detail: "Hydrus API compatibility." },
  { id: "see_local_file_paths", label: "see file paths", detail: "Reveal where files live on disk." },
];

const PRESETS: { name: string; blurb: string; perms: Permission[] }[] = [
  { name: "viewer", blurb: "read only: can look but not change anything", perms: ["search_for_and_fetch_files"] },
  { name: "tagger", blurb: "reads files and fixes tags, cannot delete", perms: ["search_for_and_fetch_files", "edit_file_tags"] },
  {
    name: "curator",
    blurb: "reads tags and trashes what slipped past, cannot change tags",
    perms: ["search_for_and_fetch_files", "import_and_delete_files"],
  },
  { name: "everything", blurb: "all permissions, like the web UI itself", perms: PERMISSIONS.map((p) => p.id) },
];

export default function KeysPage({ active, onStatus }: { active: boolean; onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const keys = useQuery({ queryKey: ["access-keys"], queryFn: () => client.accessKeys(), enabled: active });
  const [name, setName] = useState("");
  const [role, setRole] = useState<Role>("user");
  const [perms, setPerms] = useState<Set<Permission>>(() => new Set(PRESETS[1]!.perms));
  const [created, setCreated] = useState<{ name: string; key: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmRevoke, setConfirmRevoke] = useState<string | null>(null);

  useEffect(() => {
    if (active) onStatus(`access keys: ${keys.data?.length ?? 0}`);
  }, [active, keys.data, onStatus]);

  const create = useMutation({
    mutationFn: () => client.createKey({ name: name.trim() || "agent", permissions: [...perms], role, sees: null }),
    onSuccess: (r) => {
      setCreated({ name: name.trim() || "agent", key: r.access_key });
      setName("");
      setError(null);
      void qc.invalidateQueries({ queryKey: ["access-keys"] });
    },
    onError: (e) => setError((e as Error).message),
  });

  const setKeyRole = useMutation({
    mutationFn: ({ prefix, role }: { prefix: string; role: Role }) => client.setKeyRole(prefix, role),
    onSuccess: () => void qc.invalidateQueries({ queryKey: ["access-keys"] }),
    onError: (e) => setError((e as Error).message),
  });

  const revoke = useMutation({
    mutationFn: (prefix: string) => client.revokeKey(prefix),
    onSuccess: () => {
      setConfirmRevoke(null);
      void qc.invalidateQueries({ queryKey: ["access-keys"] });
    },
    onError: (e) => setError((e as Error).message),
  });

  const activePreset = useMemo(() => PRESETS.find((p) => p.perms.length === perms.size && p.perms.every((x) => perms.has(x)))?.name ?? null, [perms]);

  const toggle = (id: Permission) =>
    setPerms((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });

  return (
    <div className="keys-page">
      <aside className="keys-sidebar">
        <section className="card keys-form">
          <h3>new agent key</h3>
          <p className="muted small-note">
            Give each AI agent, script or Hydrus client its own key. The daemon checks the key's permissions on every request, and the MCP server only offers
            the tools the key allows, so a tagging agent cannot delete and a curating agent cannot retag.
          </p>
          <label>
            name
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="e.g. tag fixer, trash patrol" />
          </label>
          <label>
            role
            <Select value={role} onChange={(e) => setRole(e.target.value as Role)}>
              {ROLES.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.label}: {r.detail}
                </option>
              ))}
            </Select>
          </label>
          <div className="keys-presets">
            {PRESETS.map((p) => (
              <button key={p.name} className={"chip" + (activePreset === p.name ? " active" : "")} onClick={() => setPerms(new Set(p.perms))} title={p.blurb}>
                {p.name}
              </button>
            ))}
          </div>
          <div className="keys-perms">
            {PERMISSIONS.map((p) => (
              <label key={p.id} className={"perm" + (perms.has(p.id) ? " on" : "")}>
                <input type="checkbox" checked={perms.has(p.id)} onChange={() => toggle(p.id)} />
                <span className="perm-body">
                  <span className="perm-label">{p.label}</span>
                  <span className="perm-detail">{p.detail}</span>
                  {p.mcp && <span className="perm-mcp">MCP tools: {p.mcp}</span>}
                </span>
              </label>
            ))}
          </div>
          <button className="primary" disabled={perms.size === 0 || create.isPending} onClick={() => create.mutate()}>
            create key
          </button>
          {error && <p className="error">{error}</p>}
        </section>
      </aside>
      <div className="keys-main">
        {created && (
          <section className="card key-created">
            <h3>key for “{created.name}”</h3>
            <p className="muted small-note">Copy it now. It is stored hashed and cannot be shown again; revoke and recreate if it is lost.</p>
            <code className="key-value">{created.key}</code>
            <h4>MCP setup</h4>
            <p className="muted small-note">
              Put the <code>hyrust-mcp</code> binary on the agent's machine and add it to the agent's MCP config. For Claude Desktop that is{" "}
              <code>claude_desktop_config.json</code>; for Claude Code run the command below.
            </p>
            <pre className="key-snippet">{mcpJson(client.conn.server, created.key)}</pre>
            <pre className="key-snippet">{`claude mcp add hyrust -- hyrust-mcp --server ${serverUrl(client.conn.server)} --key ${created.key}`}</pre>
            <p className="muted small-note">
              Test it with <code>hyrust-mcp --check --server … --key …</code>, which prints the tools this key gets.
            </p>
            <button className="small" onClick={() => setCreated(null)}>
              done, I copied it
            </button>
          </section>
        )}
        <section className="card keys-list">
          <div className="section-head">
            <h3>access keys</h3>
            <span className="muted">{keys.data?.length ?? 0}</span>
          </div>
          {keys.data && keys.data.length === 0 && <p className="muted keys-empty">no keys yet; the daemon runs with --no-auth or nothing can connect</p>}
          <ul className="key-rows">
            {(keys.data ?? []).map((k) => (
              <KeyRow
                key={k.key_prefix}
                info={k}
                confirming={confirmRevoke === k.key_prefix}
                onRole={(role) => setKeyRole.mutate({ prefix: k.key_prefix, role })}
                onRevoke={() => (confirmRevoke === k.key_prefix ? revoke.mutate(k.key_prefix) : setConfirmRevoke(k.key_prefix))}
                onCancel={() => setConfirmRevoke(null)}
              />
            ))}
          </ul>
        </section>
        <ContentRulesCard keys={keys.data ?? []} />
        <TaggingRulesCard keys={keys.data ?? []} />
      </div>
    </div>
  );
}

function KeyRow({
  info,
  confirming,
  onRole,
  onRevoke,
  onCancel,
}: {
  info: AccessKeyInfo;
  confirming: boolean;
  onRole: (role: Role) => void;
  onRevoke: () => void;
  onCancel: () => void;
}) {
  const all = info.permissions.length === PERMISSIONS.length;
  const labels = all ? ["everything"] : PERMISSIONS.filter((p) => info.permissions.includes(p.id)).map((p) => p.label);
  return (
    <li className="key-row">
      <div className="key-head">
        <b>{info.name}</b>
        <code className="mono">{info.key_prefix}…</code>
        <span className="muted small-note">created {new Date(Number(info.created_ms)).toLocaleDateString()}</span>
        <span className="spacer" />
        <Select
          className="role-select"
          value={info.role}
          onChange={(e) => onRole(e.target.value as Role)}
          title="who holds this key: which content rules apply"
        >
          {ROLES.map((r) => (
            <option key={r.id} value={r.id}>
              {r.label}
            </option>
          ))}
        </Select>
        {confirming ? (
          <>
            <button className="small danger" onClick={onRevoke}>
              revoke for good
            </button>
            <button className="small link" onClick={onCancel}>
              keep
            </button>
          </>
        ) : (
          <button className="small" onClick={onRevoke}>
            revoke
          </button>
        )}
      </div>
      <div className="key-perms">
        {labels.length === 0 && <span className="chip muted">no permissions</span>}
        {labels.map((l) => (
          <span key={l} className={"chip" + (l === "everything" ? " warn" : "")}>
            {l}
          </span>
        ))}
      </div>
    </li>
  );
}

function serverUrl(server: string): string {
  return (server || window.location.origin).replace(/\/+$/, "");
}

function mcpJson(server: string, key: string): string {
  return JSON.stringify({ mcpServers: { hyrust: { command: "hyrust-mcp", args: ["--server", serverUrl(server), "--key", key] } } }, null, 2);
}

const SCOPES: { kind: RuleScope["kind"]; label: string }[] = [
  { kind: "users", label: "users and guests (everyone but staff)" },
  { kind: "non_admins", label: "everyone except admins and the owner" },
  { kind: "guests", label: "guests (browsing the booru signed out)" },
  { kind: "keys", label: "specific keys" },
];

function scopeOf(kind: RuleScope["kind"], prefixes: string[]): RuleScope {
  return kind === "keys" ? { kind, prefixes } : { kind };
}

/// Content rules: tags whose files some keys never see. A rule names tags
/// and who it applies to; the daemon keeps those files out of every answer
/// to those keys: searches, thumbnails, file details, the Hydrus-compatible
/// API, MCP tools.
function ContentRulesCard({ keys }: { keys: AccessKeyInfo[] }) {
  const client = useClient();
  const qc = useQueryClient();
  const rules = useQuery({ queryKey: ["content-rules"], queryFn: () => client.contentRules() });
  const [draft, setDraft] = useState<ContentRule[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const list = draft ?? rules.data?.rules ?? [];
  const dirty = draft !== null;
  const save = useMutation({
    mutationFn: () => client.setContentRules({ rules: list }),
    onSuccess: () => {
      setDraft(null);
      setError(null);
      void qc.invalidateQueries({ queryKey: ["content-rules"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  const update = (i: number, patch: Partial<ContentRule>) => setDraft(list.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  return (
    <section className="card content-rules">
      <div className="section-head">
        <h3>content rules</h3>
        <span className="muted">{list.length}</span>
      </div>
      <p className="muted small-note">
        Hide files with certain tags from some keys. The files simply do not exist for those keys: searches skip them, thumbnails and details answer not found,
        and the same applies through the Hydrus-compatible API and MCP tools. Tags count as displayed, so siblings and parents are covered. Admins see
        everything unless a rule names their key.
      </p>
      {list.length === 0 && <p className="muted keys-empty">no rules; every key sees everything its permissions allow</p>}
      {list.map((r, i) => (
        <div className="rule" key={r.id || `new-${i}`}>
          <div className="rule-head">
            <input value={r.name} placeholder="rule name, e.g. nothing for the lads" onChange={(e) => update(i, { name: e.target.value })} />
            <button className="small danger" onClick={() => setDraft(list.filter((_, j) => j !== i))}>
              remove
            </button>
          </div>
          <label>
            hide files tagged (tags separated by spaces; a tag's own spaces as underscores)
            <TagListInput value={r.tags} placeholder="e.g. female rating:explicit red_fox" onChange={(tags) => update(i, { tags })} />
          </label>
          <label>
            applies to
            <Select
              value={r.scope.kind}
              onChange={(e) => update(i, { scope: scopeOf(e.target.value as RuleScope["kind"], r.scope.kind === "keys" ? r.scope.prefixes : []) })}
            >
              {SCOPES.map((s) => (
                <option key={s.kind} value={s.kind}>
                  {s.label}
                </option>
              ))}
            </Select>
          </label>
          {r.scope.kind === "keys" && (
            <div className="rule-keys">
              {keys.length === 0 && <span className="muted small-note">no keys to pick from</span>}
              {keys.map((k) => {
                const on = r.scope.kind === "keys" && r.scope.prefixes.includes(k.key_prefix);
                return (
                  <label key={k.key_prefix} className={"chip" + (on ? " active" : "")}>
                    <input
                      type="checkbox"
                      checked={on}
                      onChange={() =>
                        update(i, {
                          scope: scopeOf(
                            "keys",
                            on
                              ? (r.scope.kind === "keys" ? r.scope.prefixes : []).filter((p) => p !== k.key_prefix)
                              : [...(r.scope.kind === "keys" ? r.scope.prefixes : []), k.key_prefix],
                          ),
                        })
                      }
                    />
                    {k.name} <code className="mono">{k.key_prefix}</code>
                  </label>
                );
              })}
            </div>
          )}
        </div>
      ))}
      {error && <p className="error">{error}</p>}
      <div className="row">
        <button className="small" onClick={() => setDraft([...list, { id: 0, name: "", tags: [], scope: { kind: "users" } }])}>
          add rule
        </button>
        <span className="spacer" />
        {dirty && (
          <button className="small" onClick={() => setDraft(null)}>
            discard changes
          </button>
        )}
        <button className="primary" disabled={!dirty || save.isPending} onClick={() => save.mutate()}>
          save rules
        </button>
      </div>
    </section>
  );
}

/// Tagging rules: files some keys may see but not tag, by the site they
/// came from or a tag they carry. Made for keys handed to an AI tagger; the
/// daemon checks every tag edit, so the agent cannot get round them.
function TaggingRulesCard({ keys }: { keys: AccessKeyInfo[] }) {
  const client = useClient();
  const qc = useQueryClient();
  const rules = useQuery({ queryKey: ["tagging-rules"], queryFn: () => client.taggingRules() });
  const [draft, setDraft] = useState<TaggingRule[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const list = draft ?? rules.data?.rules ?? [];
  const dirty = draft !== null;
  const save = useMutation({
    mutationFn: () => client.setTaggingRules({ rules: list }),
    onSuccess: () => {
      setDraft(null);
      setError(null);
      void qc.invalidateQueries({ queryKey: ["tagging-rules"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  // Taking AI tags off the files a rule names: counted first, then asked.
  const [clearing, setClearing] = useState<{ rule: TaggingRule; files: number; tags: number; service: string } | null>(null);
  // Which tags the button removes: "" for those an AI key applied, or a
  // tag service's id for every tag in it (a tagger with a service of its own).
  const [from, setFrom] = useState("");
  const services = useQuery({ queryKey: ["services"], queryFn: () => client.services(), staleTime: 60_000 });
  const subscriptions = useQuery({ queryKey: ["subscriptions"], queryFn: () => client.subscriptions() });
  const subs = subscriptions.data ?? [];
  const tagServices = (services.data ?? []).filter((x) => x.kind.toLowerCase().includes("tag"));
  const fromName = (id: string) => tagServices.find((x) => String(x.id) === id)?.name ?? id;
  const body = (rule: TaggingRule, service: string, dry_run: boolean) => ({ sites: rule.sites, tags: rule.tags, subscriptions: rule.subscriptions ?? [], dry_run, ...(service ? { service } : {}) });
  const [cleared, setCleared] = useState<string | null>(null);
  const count = useMutation({
    mutationFn: (rule: TaggingRule) => client.clearAiTags(body(rule, from, true)).then((r) => ({ rule, service: from, ...r })),
    onSuccess: (r) => {
      setError(null);
      setCleared(null);
      if (r.tags === 0)
        setCleared(
          r.service
            ? `no tags in "${fromName(r.service)}" on the files "${r.rule.name || "this rule"}" names`
            : `no tags recorded as applied by an AI key on the files "${r.rule.name || "this rule"}" names. If your tagger wrote to a tag service of its own, choose that service beside the button.`,
        );
      else setClearing(r);
    },
    onError: (e) => setError((e as Error).message),
  });
  const clear = useMutation({
    mutationFn: (c: { rule: TaggingRule; service: string }) => client.clearAiTags(body(c.rule, c.service, false)),
    onSuccess: (r) => {
      setClearing(null);
      setCleared(`removed ${r.tags.toLocaleString()} tags from ${r.files.toLocaleString()} files`);
      void qc.invalidateQueries({ queryKey: ["search"] });
    },
    onError: (e) => {
      setClearing(null);
      setError((e as Error).message);
    },
  });
  const update = (i: number, patch: Partial<TaggingRule>) => setDraft(list.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  return (
    <section className="card content-rules tagging-rules">
      <div className="section-head">
        <h3>tagging rules</h3>
        <span className="muted">{list.length}</span>
      </div>
      <p className="muted small-note">
        Keep some keys from tagging certain files, for a key you hand to an AI tagger: files that came from a site (they arrived with that site's tags), or
        files carrying a tag you choose. The key still sees the files; its tag edits to them are refused, through the native API, the Hydrus-compatible API
        and MCP tools alike, and the agent is told which rule stopped it. A site covers its subdomains: e621.net also means static1.e621.net.
      </p>
      {list.length === 0 && <p className="muted keys-empty">no rules; a key that may edit tags may tag every file it sees</p>}
      {list.map((r, i) => (
        <div className="rule" key={r.id || `new-${i}`}>
          <div className="rule-head">
            <input value={r.name} placeholder="rule name, e.g. leave e621 files alone" onChange={(e) => update(i, { name: e.target.value })} />
            <button className="small danger" onClick={() => setDraft(list.filter((_, j) => j !== i))}>
              remove
            </button>
          </div>
          <label>
            do not tag files from these sites (comma separated)
            <ListInput value={r.sites} placeholder="e.g. e621.net, danbooru.donmai.us" onChange={(sites) => update(i, { sites })} />
          </label>
          <div className="rule-subs">
            <span className="rule-label">or files these subscriptions brought in</span>
            <div className="rule-keys">
              {subs.length === 0 && <span className="muted small-note">no subscriptions yet</span>}
              {subs.map((sub) => {
                const id = Number(sub.id);
                const on = (r.subscriptions ?? []).includes(id);
                return (
                  <label key={id} className={"chip" + (on ? " active" : "")} title={sub.gug}>
                    <input
                      type="checkbox"
                      checked={on}
                      onChange={() => update(i, { subscriptions: on ? r.subscriptions.filter((x) => x !== id) : [...(r.subscriptions ?? []), id] })}
                    />
                    {sub.name}
                  </label>
                );
              })}
            </div>
          </div>
          <label>
            or files tagged (tags separated by spaces; a tag's own spaces as underscores)
            <TagListInput value={r.tags} placeholder="e.g. tagged_by_hand" onChange={(tags) => update(i, { tags })} />
          </label>
          <label>
            applies to
            <Select
              value={r.scope.kind}
              onChange={(e) => update(i, { scope: scopeOf(e.target.value as RuleScope["kind"], r.scope.kind === "keys" ? r.scope.prefixes : []) })}
            >
              {SCOPES.map((s) => (
                <option key={s.kind} value={s.kind}>
                  {s.label}
                </option>
              ))}
            </Select>
          </label>
          {r.scope.kind === "keys" && (
            <div className="rule-keys">
              {keys.length === 0 && <span className="muted small-note">no keys to pick from</span>}
              {keys.map((k) => {
                const on = r.scope.kind === "keys" && r.scope.prefixes.includes(k.key_prefix);
                return (
                  <label key={k.key_prefix} className={"chip" + (on ? " active" : "")}>
                    <input
                      type="checkbox"
                      checked={on}
                      onChange={() =>
                        update(i, {
                          scope: scopeOf(
                            "keys",
                            on
                              ? (r.scope.kind === "keys" ? r.scope.prefixes : []).filter((p) => p !== k.key_prefix)
                              : [...(r.scope.kind === "keys" ? r.scope.prefixes : []), k.key_prefix],
                          ),
                        })
                      }
                    />
                    {k.name} <code className="mono">{k.key_prefix}</code>
                  </label>
                );
              })}
            </div>
          )}
          <div className="row rule-clear">
            <button
              className="small"
              disabled={count.isPending || (r.sites.length === 0 && r.tags.length === 0 && (r.subscriptions ?? []).length === 0)}
              title="count the tags to remove from the files this rule names, then ask before removing them"
              onClick={() => count.mutate(r)}
            >
              remove tags already on these files…
            </button>
            <Select value={from} onChange={(e) => setFrom(e.target.value)} title="which tags to remove from the files this rule names">
              <option value="">tags an AI key applied</option>
              {tagServices.map((x) => (
                <option key={x.id} value={String(x.id)}>
                  every tag in "{x.name}"
                </option>
              ))}
            </Select>
          </div>
        </div>
      ))}
      {error && <p className="error">{error}</p>}
      {cleared && <p className="muted small-note">{cleared}</p>}
      {clearing && (
        <ConfirmDialog
          title={`remove ${clearing.tags.toLocaleString()} tags from ${clearing.files.toLocaleString()} files?`}
          body={
            clearing.service
              ? `Every tag in the tag service "${fromName(clearing.service)}" is removed from the files this rule names, whoever applied it. Tags in other services, and every other file, stay as they are. There is no undo short of a database backup.`
              : "Only tags an AI key applied are removed, and only from the files this rule names. Tags that came with the files, and tags people added, stay. There is no undo: the tagger would have to tag the files again."
          }
          confirmLabel="remove the tags"
          pending={clear.isPending}
          onConfirm={() => clear.mutate({ rule: clearing.rule, service: clearing.service })}
          onCancel={() => setClearing(null)}
        />
      )}
      <div className="row">
        <button className="small" onClick={() => setDraft([...list, { id: 0, name: "", sites: [], tags: [], subscriptions: [], scope: { kind: "keys", prefixes: [] } }])}>
          add rule
        </button>
        <span className="spacer" />
        {dirty && (
          <button className="small" onClick={() => setDraft(null)}>
            discard changes
          </button>
        )}
        <button className="primary" disabled={!dirty || save.isPending} onClick={() => save.mutate()}>
          save rules
        </button>
      </div>
    </section>
  );
}
