import Select from "./Select";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { AccountSettings } from "../api/bindings/AccountSettings";
import type { BlockInfo } from "../api/bindings/BlockInfo";
import type { BlockKind } from "../api/bindings/BlockKind";
import type { InviteInfo } from "../api/bindings/InviteInfo";
import type { Role } from "../api/bindings/Role";
import type { UserInfo } from "../api/bindings/UserInfo";
import type { UserSource } from "../api/bindings/UserSource";
import { useClient } from "../api/context";
import { BlockDialog, BlocksCard, timeLeft, useNow } from "./Blocks";
import IdentityCard from "./IdentityCard";
import RolesCard, { RolePill, roleColour } from "./RolesCard";
import type { CustomRole } from "../api/bindings/CustomRole";
import RequestsCard from "./RequestsCard";
import ReportsCard from "./ReportsCard";

/// Accounts: the people who sign in to the booru (and, staff, to this
/// app). Guests are anyone not signed in. A moderator approves sign-ups;
/// an admin makes users moderators, removes them and hands out invite
/// codes; the owner does that to admins too and makes admins. The owner
/// is permanent and stands above every role: it cannot be handed on.

const RANK: Record<Role, number> = { guest: 0, unverified: 1, user: 2, bot: 2, moderator: 3, admin: 4, owner: 5 };
const at = (r: Role | undefined, min: Role) => r !== undefined && RANK[r] >= RANK[min];

/// The roles `me` may give an account that has `target` now.
function assignable(me: Role | undefined, target: Role): Role[] {
  if (me === "owner" && target !== "owner") return ["unverified", "user", "moderator", "admin"];
  if (me === "admin" && RANK[target] < RANK.admin) return ["unverified", "user", "moderator"];
  return [];
}

function sourceLabel(s: UserSource): string {
  if (s === "local") return "password";
  if ("proxy" in s) return "proxy";
  if ("oidc" in s) return "OpenID Connect";
  return `sync: ${s.sync.source}`;
}

const when = (ms: number | null) => (ms ? new Date(Number(ms)).toLocaleDateString() : "never");

export default function AccountsPage({ onStatus }: { onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const me = useQuery({ queryKey: ["auth-me"], queryFn: () => client.me() });
  const cfg = useQuery({ queryKey: ["auth-config"], queryFn: () => client.authConfig() });
  const role = me.data?.role;
  const users = useQuery({ queryKey: ["users"], queryFn: () => client.users(), enabled: at(role, "moderator") });
  const invites = useQuery({ queryKey: ["invites"], queryFn: () => client.invites(), enabled: at(role, "admin") });
  const settings = useQuery({ queryKey: ["account-settings"], queryFn: () => client.accountSettings(), enabled: at(role, "moderator") });
  const blocks = useQuery({ queryKey: ["blocks"], queryFn: () => client.blocks(), enabled: at(role, "moderator") });
  // A server from before roles could be made answers 404: the card then says so.
  const roles = useQuery({ queryKey: ["roles"], queryFn: () => client.roles(), enabled: at(role, "moderator"), retry: false });
  // The kick or ban being written: for an account, or (null) for addresses alone.
  const [blocking, setBlocking] = useState<{ user: { id: number; name: string } | null; kind: BlockKind } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refresh = () => {
    for (const k of ["users", "invites", "account-settings", "auth-config", "auth-me", "blocks", "audit", "roles"]) void qc.invalidateQueries({ queryKey: [k] });
  };
  const act = useMutation({
    mutationFn: (f: () => Promise<unknown>) => f(),
    onSuccess: () => {
      setError(null);
      refresh();
    },
    onError: (e) => setError((e as Error).message),
  });
  const run = (f: () => Promise<unknown>, done?: string) =>
    act.mutate(f, {
      onSuccess: () => {
        if (done) onStatus(done);
      },
    });

  // Waiting for approval: unverified accounts ("pending" is how they were kept before that role).
  const waiting = (u: { status: string; role: Role }) => u.status === "pending" || (u.role === "unverified" && u.status === "active");
  const pending = (users.data ?? []).filter(waiting);
  const others = (users.data ?? []).filter((u) => !waiting(u));

  return (
    <div className="keys-page accounts-page">
      <aside className="keys-sidebar">
        <section className="card keys-form">
          <h3>you</h3>
          {me.data && (
            <p className="muted small-note">
              {me.data.kind === "session" ? "signed in as " : me.data.kind === "key" ? "connected with the key " : "connected as "}
              <b>{me.data.name}</b> · {me.data.role}
            </p>
          )}
          {me.data?.kind === "session" && <PasswordForm onDone={() => onStatus("password changed; your other sessions ended")} />}
        </section>
        {cfg.data && !cfg.data.has_owner && at(role, "admin") && <ClaimOwner onDone={refresh} />}
        {settings.data && <SettingsCard value={settings.data} users={users.data ?? []} canEdit={at(role, "admin")} onSave={(s) => run(() => client.setAccountSettings(s), "account settings saved")} />}
        {at(role, "admin") && <NewAccount myRole={role!} onCreate={(name, password, r) => run(() => client.createUser({ name, password, role: r }), `added ${name}`)} />}
        {error && <p className="error">{error}</p>}
      </aside>
      <div className="keys-main">
        {!at(role, "moderator") && me.data && (
          <section className="card keys-form">
            <p className="muted">Managing accounts needs a moderator or above.</p>
          </section>
        )}
        {at(role, "moderator") && (
          <section className={"card keys-list" + (pending.length > 0 ? " attention" : "")}>
            <div className="section-head">
              <h3>waiting for approval</h3>
              <span className="muted">{pending.length}</span>
            </div>
            {pending.length === 0 && <p className="muted keys-empty">nobody is waiting</p>}
            <ul className="key-rows">
              {pending.map((u) => (
                <li key={u.id} className="key-row">
                  <div className="key-head">
                    <b>{u.name}</b>
                    <span className="muted small-note">signed up {when(u.created_ms)}</span>
                    <span className="spacer" />
                    <button className="small primary" onClick={() => run(() => client.approveUser(u.id), `approved ${u.name}`)}>
                      approve
                    </button>
                    <button className="small" onClick={() => run(() => client.rejectUser(u.id), `turned down ${u.name}`)}>
                      turn down
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          </section>
        )}
        <ReportsCard onStatus={onStatus} />
        <RequestsCard onStatus={onStatus} />
        {at(role, "moderator") && (
          <section className="card keys-list">
            <div className="section-head">
              <h3>accounts</h3>
              <span className="muted">{others.length}</span>
            </div>
            <ul className="key-rows">
              {others.map((u) => (
                <UserRow
                  key={u.id}
                  u={u}
                  myRole={role}
                  myId={me.data?.user?.id ?? null}
                  custom={roles.data?.roles ?? []}
                  mayGive={!!roles.data?.may_edit}
                  run={run}
                  block={(blocks.data ?? []).find((b) => b.active && b.user === u.id) ?? null}
                  onBlock={(kind) => setBlocking({ user: { id: u.id, name: u.name }, kind })}
                />
              ))}
            </ul>
          </section>
        )}
        {at(role, "moderator") && (
          <BlocksCard
            blocks={blocks.data ?? []}
            canAddresses={at(role, "admin")}
            onBlockAddress={() => setBlocking({ user: null, kind: "ban" })}
            onLift={(b) => run(() => client.liftBlock(b.id), `lifted the ${b.kind} on ${b.user_name ?? "that address"}`)}
          />
        )}
        {roles.data && <RolesCard info={roles.data} users={users.data ?? []} owner={role === "owner"} run={run} />}
        {!roles.data && roles.isError && at(role, "admin") && (
          <section className="card keys-list">
            <div className="section-head">
              <h3>roles</h3>
            </div>
            <p className="error">
              {/404|not found/i.test((roles.error as Error).message)
                ? "This server is from before roles could be made. Update the server (hyrustd) to make roles with a name, a colour and permissions of their own."
                : `The server would not list the roles: ${(roles.error as Error).message}`}
            </p>
          </section>
        )}
        {at(role, "admin") && <InvitesCard invites={invites.data ?? []} run={run} />}
        {role === "owner" && <IdentityCard onStatus={onStatus} />}
      </div>
      {blocking && (
        <BlockDialog
          user={blocking.user}
          kind={blocking.kind}
          canAddresses={at(role, "admin")}
          onCancel={() => setBlocking(null)}
          onSubmit={(b) => {
            run(() => client.createBlock(b), `${b.kind === "kick" ? "kicked" : "banned"} ${blocking.user?.name ?? "that address"}`);
            setBlocking(null);
          }}
        />
      )}
    </div>
  );
}

function UserRow({
  u,
  myRole,
  myId,
  custom,
  mayGive,
  run,
  block,
  onBlock,
}: {
  u: UserInfo;
  myRole: Role | undefined;
  myId: number | null;
  /// The roles of the library's own, highest first.
  custom: CustomRole[];
  /// Whether the caller may give them.
  mayGive: boolean;
  run: (f: () => Promise<unknown>, done?: string) => void;
  /// The kick or ban on this account now, if there is one.
  block: BlockInfo | null;
  onBlock: (kind: BlockKind) => void;
}) {
  const client = useClient();
  const [confirm, setConfirm] = useState<"remove" | null>(null);
  const [resetting, setResetting] = useState(false);
  const [pw, setPw] = useState("");
  const roles = assignable(myRole, u.role);
  const local = u.source === "local";
  const manage = roles.length > 0;
  const now = useNow(block ? 1000 : 60000);
  const kept = block && (block.until_ms === null || block.until_ms > now) ? block : null;
  // Moderators and above keep out anyone below their own role.
  const canBlock = at(myRole, "moderator") && u.id !== myId && RANK[myRole!] > RANK[u.role];
  // roles of the library's own this one may give: at a rank it may give
  const own = custom.filter((r) => mayGive && roles.includes(r.base));
  // those it holds, highest first; the highest decides and gives its colour
  const holding = custom.filter((r) => (u.custom_roles ?? []).includes(r.id) || u.custom_role === r.id);
  const ids = holding.map((r) => r.id);
  // the owner takes their own labels off and puts any on; others, whoever gives the role
  const ownerSelf = u.id === myId && u.role === "owner";
  const addable = (ownerSelf ? custom : manage && local ? own : []).filter((r) => !ids.includes(r.id));
  return (
    <li className={"key-row" + (u.status === "disabled" ? " disabled" : "")}>
      <div className="key-head">
        {holding[0] && <span className="role-dot" style={{ background: roleColour(holding[0]) ?? "var(--muted)" }} />}
        <b style={{ color: u.status === "disabled" ? undefined : roleColour(holding[0]) }}>{u.name}</b>
        {u.id === myId && <span className="chip">you</span>}
        {holding.map((r) => (
          <RolePill
            key={r.id}
            role={r}
            onRemove={
              ownerSelf || (local && own.some((o) => o.id === r.id))
                ? () => run(() => client.setRoles(u.id, ids.filter((x) => x !== r.id)), `took ${r.name} off ${ownerSelf ? "you" : u.name}`)
                : undefined
            }
          />
        ))}
        <span className="muted small-note">
          {sourceLabel(u.source)} · last sign-in {when(u.last_login_ms)}
          {u.invite ? ` · invite ${u.invite}` : ""}
        </span>
        <span className="spacer" />
        {addable.length > 0 && (
          <Select
            className="role-select"
            value=""
            onChange={(e) => {
              const r = addable.find((x) => String(x.id) === e.target.value);
              if (r) run(() => client.setRoles(u.id, [...ids, r.id]), ownerSelf ? `you wear ${r.name} (still the owner)` : `${u.name} has the role ${r.name}`);
            }}
          >
            <option value="">add a role</option>
            {addable.map((r) => (
              <option key={r.id} value={String(r.id)}>
                {r.name}
              </option>
            ))}
          </Select>
        )}
        {manage && local ? (
          <Select
            className="role-select"
            value={u.role}
            onChange={(e) => run(() => client.updateUser(u.id, { role: e.target.value as Role }), holding.length ? `${u.name} is now ${e.target.value} (their roles taken off)` : `${u.name} is now ${e.target.value}`)}
          >
            {roles.map((r) => (
              <option key={r} value={r}>
                {r}
              </option>
            ))}
          </Select>
        ) : (
          <span
            className={"chip" + (u.role === "owner" ? " warn" : "")}
            title={u.role === "owner" ? "The owner stands above every role, for good: roles worn show their names and colour and take nothing away." : local ? "" : "this role comes from another service"}
          >
            {u.role}
          </span>
        )}
        {u.status === "disabled" && <span className="chip muted">disabled</span>}
        {kept && (
          <span className="chip warn" title={kept.reason || undefined}>
            {kept.kind === "kick" ? "kicked" : "banned"} · {kept.until_ms === null ? "for good" : timeLeft(kept.until_ms - now)}
          </span>
        )}
      </div>
      {!manage && canBlock && !kept && (
        <div className="account-actions">
          <button className="small" onClick={() => onBlock("kick")}>
            kick
          </button>
          <button className="small" onClick={() => onBlock("ban")}>
            ban
          </button>
        </div>
      )}
      {manage && (
        <div className="account-actions">
          {canBlock && !kept && (
            <>
              <button className="small" onClick={() => onBlock("kick")}>
                kick
              </button>
              <button className="small" onClick={() => onBlock("ban")}>
                ban
              </button>
            </>
          )}
          <button className="small" onClick={() => run(() => client.updateUser(u.id, { disabled: u.status !== "disabled" }), `${u.name} ${u.status === "disabled" ? "enabled" : "disabled"}`)}>
            {u.status === "disabled" ? "enable" : "disable"}
          </button>
          {local &&
            (resetting ? (
              <>
                <input type="password" value={pw} onChange={(e) => setPw(e.target.value)} placeholder="new password (8+)" autoComplete="new-password" />
                <button
                  className="small primary"
                  disabled={pw.length < 8}
                  onClick={() => {
                    run(() => client.updateUser(u.id, { password: pw }), `${u.name}'s password reset`);
                    setPw("");
                    setResetting(false);
                  }}
                >
                  set
                </button>
                <button className="small link" onClick={() => setResetting(false)}>
                  cancel
                </button>
              </>
            ) : (
              <button className="small" onClick={() => setResetting(true)}>
                reset password
              </button>
            ))}
          <button className={"small" + (confirm === "remove" ? " danger" : "")} onClick={() => (confirm === "remove" ? run(() => client.deleteUser(u.id), `removed ${u.name}`) : setConfirm("remove"))}>
            {confirm === "remove" ? "remove for good" : "remove"}
          </button>
          {confirm && (
            <button className="small link" onClick={() => setConfirm(null)}>
              keep
            </button>
          )}
        </div>
      )}
    </li>
  );
}

function SettingsCard({
  value,
  users,
  canEdit,
  onSave,
}: {
  value: AccountSettings;
  users: UserInfo[];
  canEdit: boolean;
  onSave: (s: AccountSettings) => void;
}) {
  const [draft, setDraft] = useState<AccountSettings | null>(null);
  const s = draft ?? value;
  const set = (patch: Partial<AccountSettings>) => setDraft({ ...s, ...patch });
  const closed = !s.signup_open && !s.signup_approval && !s.signup_invites;
  return (
    <section className="card keys-form account-settings">
      <h3>sign-up and guests</h3>
      <label className="inline">
        <input type="checkbox" disabled={!canEdit} checked={s.guest_browse} onChange={(e) => set({ guest_browse: e.target.checked })} />
        guests may browse the booru <span className="muted small-note">(content rules for guests apply; this app stays closed to them)</span>
      </label>
      <label className="inline">
        <input type="checkbox" disabled={!canEdit} checked={s.signup_approval} onChange={(e) => set({ signup_approval: e.target.checked })} />
        sign-ups wait for a moderator's approval
      </label>
      <label className="inline">
        <input type="checkbox" disabled={!canEdit} checked={s.signup_invites} onChange={(e) => set({ signup_invites: e.target.checked })} />
        an invite code lets people in at once
      </label>
      <label className="inline">
        <input type="checkbox" disabled={!canEdit} checked={s.signup_open} onChange={(e) => set({ signup_open: e.target.checked })} />
        open: anyone who signs up is a user at once
      </label>
      <p className="muted small-note">
        {closed
          ? "Sign-up is closed: accounts are added here only."
          : s.signup_open
            ? "Anyone can sign up and use the booru straight away."
            : s.signup_approval && s.signup_invites
              ? "With a code, people get in at once; without one, they wait for approval."
              : s.signup_invites
                ? "Signing up needs an invite code."
                : "Every sign-up waits for approval."}
      </p>
      <label>
        sign-ins last (days)
        <input type="number" min={1} max={3650} disabled={!canEdit} value={s.session_days} onChange={(e) => set({ session_days: Math.max(1, Number(e.target.value) || 1) })} />
      </label>
      <h3>subscription requests</h3>
      <label>
        accepted or denied by
        <Select disabled={!canEdit} value={s.request_role} onChange={(e) => set({ request_role: e.target.value as Role })}>
          <option value="user">users and above</option>
          <option value="moderator">moderators and above</option>
          <option value="admin">admins and the owner</option>
          <option value="owner">the owner only</option>
        </Select>
      </label>
      {(() => {
        // Accounts below that role can be let in one by one.
        const below = users.filter((u) => u.status === "active" && RANK[u.role] >= RANK.user && RANK[u.role] < RANK[s.request_role]);
        if (below.length === 0) return null;
        return (
          <div className="request-users">
            <span className="muted small-note">and these accounts as well:</span>
            {below.map((u) => (
              <label className="inline" key={u.id}>
                <input
                  type="checkbox"
                  disabled={!canEdit}
                  checked={s.request_users.includes(u.id)}
                  onChange={(e) => set({ request_users: e.target.checked ? [...s.request_users, u.id] : s.request_users.filter((x) => x !== u.id) })}
                />
                {u.name} <span className="muted small-note">({u.role})</span>
              </label>
            ))}
          </div>
        );
      })()}
      <h3>post review</h3>
      <label>
        reported posts are reviewed by
        <Select disabled={!canEdit} value={s.report_role} onChange={(e) => set({ report_role: e.target.value as Role })}>
          <option value="user">users and above</option>
          <option value="moderator">moderators and above</option>
          <option value="admin">admins and the owner</option>
          <option value="owner">the owner only</option>
        </Select>
      </label>
      {(() => {
        const below = users.filter((u) => u.status === "active" && RANK[u.role] >= RANK.user && RANK[u.role] < RANK[s.report_role]);
        if (below.length === 0) return null;
        return (
          <div className="request-users">
            <span className="muted small-note">and these accounts as well:</span>
            {below.map((u) => (
              <label className="inline" key={u.id}>
                <input
                  type="checkbox"
                  disabled={!canEdit}
                  checked={s.report_users.includes(u.id)}
                  onChange={(e) => set({ report_users: e.target.checked ? [...s.report_users, u.id] : s.report_users.filter((x) => x !== u.id) })}
                />
                {u.name} <span className="muted small-note">({u.role})</span>
              </label>
            ))}
          </div>
        );
      })()}
      {canEdit && (
        <button
          className="primary"
          disabled={!draft}
          onClick={() => {
            onSave(s);
            setDraft(null);
          }}
        >
          save
        </button>
      )}
    </section>
  );
}

function NewAccount({ myRole, onCreate }: { myRole: Role; onCreate: (name: string, password: string, role: Role) => void }) {
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [role, setRole] = useState<Role>("user");
  const roles: Role[] = myRole === "owner" ? ["user", "moderator", "admin"] : ["user", "moderator"];
  return (
    <section className="card keys-form">
      <h3>add an account</h3>
      <label>
        name
        <input value={name} onChange={(e) => setName(e.target.value)} placeholder="3 to 32 letters, digits, _ - ." autoComplete="off" />
      </label>
      <label>
        password
        <input type="password" value={password} onChange={(e) => setPassword(e.target.value)} placeholder="at least 8 characters" autoComplete="new-password" />
      </label>
      <label>
        role
        <Select value={role} onChange={(e) => setRole(e.target.value as Role)}>
          {roles.map((r) => (
            <option key={r} value={r}>
              {r}
            </option>
          ))}
        </Select>
      </label>
      <button
        className="primary"
        disabled={name.trim().length < 3 || password.length < 8}
        onClick={() => {
          onCreate(name.trim(), password, role);
          setName("");
          setPassword("");
        }}
      >
        add
      </button>
    </section>
  );
}

function InvitesCard({ invites, run }: { invites: InviteInfo[]; run: (f: () => Promise<unknown>, done?: string) => void }) {
  const client = useClient();
  const [uses, setUses] = useState("1");
  const [expires, setExpires] = useState("");
  const [note, setNote] = useState("");
  const create = () => {
    const max_uses = uses.trim() === "" ? null : Math.max(1, Number(uses) || 1);
    // the end of the chosen day, local time
    const expires_ms = expires ? new Date(`${expires}T23:59:59`).getTime() : null;
    run(() => client.createInvite({ max_uses, expires_ms, note }), "invite code made");
    setNote("");
  };
  return (
    <section className="card keys-list">
      <div className="section-head">
        <h3>invite codes</h3>
        <span className="muted">{invites.filter((i) => i.usable).length} usable</span>
      </div>
      <div className="invite-form">
        <label>
          uses
          <input type="number" min={1} value={uses} onChange={(e) => setUses(e.target.value)} placeholder="unlimited" />
        </label>
        <label>
          expires
          <input type="date" value={expires} onChange={(e) => setExpires(e.target.value)} />
        </label>
        <label className="grow">
          note
          <input value={note} onChange={(e) => setNote(e.target.value)} placeholder="who it is for" />
        </label>
        <button className="primary" onClick={create}>
          make code
        </button>
      </div>
      <p className="muted small-note invite-note">Leave uses empty for unlimited and expires empty for never.</p>
      <ul className="key-rows">
        {invites.map((i) => (
          <li key={i.code} className={"key-row" + (i.usable ? "" : " disabled")}>
            <div className="key-head">
              <code className="mono invite-code">{i.code}</code>
              <button className="small link" onClick={() => void navigator.clipboard?.writeText(i.code)} title="copy">
                copy
              </button>
              <span className="muted small-note">
                {i.uses}/{i.max_uses ?? "∞"} used · {i.expires_ms ? `expires ${when(i.expires_ms)}` : "never expires"} · by {i.created_by}
                {i.note ? ` · ${i.note}` : ""}
                {i.used_by.length > 0 ? ` · used by ${i.used_by.join(", ")}` : ""}
              </span>
              <span className="spacer" />
              {!i.usable && <span className="chip muted">{i.max_uses !== null && i.uses >= i.max_uses ? "used up" : "expired"}</span>}
              <button className="small" onClick={() => run(() => client.revokeInvite(i.code), `revoked ${i.code}`)}>
                revoke
              </button>
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

function ClaimOwner({ onDone }: { onDone: () => void }) {
  const client = useClient();
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <section className="card keys-form">
      <h3>claim ownership</h3>
      <p className="muted small-note">This library has no owner yet. Make your own account as the owner: the one person who makes admins. Ownership is for good: it cannot be handed to anyone else.</p>
      <label>
        name
        <input value={name} onChange={(e) => setName(e.target.value)} autoComplete="username" />
      </label>
      <label>
        password
        <input type="password" value={password} onChange={(e) => setPassword(e.target.value)} placeholder="at least 8 characters" autoComplete="new-password" />
      </label>
      <button
        className="primary"
        disabled={name.trim().length < 3 || password.length < 8}
        onClick={() =>
          client
            .claimOwner({ name: name.trim(), password })
            .then(() => {
              setError(null);
              onDone();
            })
            .catch((e: Error) => setError(e.message))
        }
      >
        become the owner
      </button>
      {error && <p className="error">{error}</p>}
    </section>
  );
}

function PasswordForm({ onDone }: { onDone: () => void }) {
  const client = useClient();
  const [old, setOld] = useState("");
  const [next, setNext] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <div className="password-form">
      <input type="password" value={old} onChange={(e) => setOld(e.target.value)} placeholder="current password" autoComplete="current-password" />
      <input type="password" value={next} onChange={(e) => setNext(e.target.value)} placeholder="new password (8+)" autoComplete="new-password" />
      <button
        className="small"
        disabled={!old || next.length < 8}
        onClick={() =>
          client
            .changePassword(old, next)
            .then(() => {
              setOld("");
              setNext("");
              setError(null);
              onDone();
            })
            .catch((e: Error) => setError(e.message))
        }
      >
        change password
      </button>
      {error && <p className="error">{error}</p>}
    </div>
  );
}
