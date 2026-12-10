import { useState } from "react";
import type { CustomRole } from "../api/bindings/CustomRole";
import type { Permission } from "../api/bindings/Permission";
import type { Role } from "../api/bindings/Role";
import type { RolesInfo } from "../api/bindings/RolesInfo";
import type { SeesLevel } from "../api/bindings/SeesLevel";
import type { UserInfo } from "../api/bindings/UserInfo";
import { useClient } from "../api/context";
import { PERMISSIONS } from "./KeysPage";
import Select from "./Select";

/// Roles of the library's own making, as the desktop app's Accounts page
/// has them (and as Discord does): ranked highest first; an account may
/// hold several and the highest it holds decides. Each stands at a
/// built-in rank (user, moderator or admin), which says whom it may
/// manage, and never goes above a role of a higher rank. The owner stands
/// above them all.

/// The swatches to pick a role's colour from (Discord's).
export const ROLE_COLOURS = [
  "#1abc9c", "#2ecc71", "#3498db", "#9b59b6", "#e91e63", "#f1c40f", "#e67e22", "#e74c3c", "#95a5a6", "#607d8b",
  "#11806a", "#1f8b4c", "#206694", "#71368a", "#ad1457", "#c27c0e", "#a84300", "#992d22", "#979c9f", "#546e7a",
];

const BASES: [Role, string][] = [
  ["user", "a user's"],
  ["moderator", "a moderator's"],
  ["admin", "an admin's"],
];

const SEES: [SeesLevel | "", string][] = [
  ["", "what its rank sees"],
  ["everything", "everything"],
  ["staff", "what staff see"],
  ["users", "what users see"],
  ["guests", "what guests see"],
];

const SEES_OF: Record<string, SeesLevel> = { user: "users", moderator: "staff", admin: "staff" };

export const isColour = (c: string) => /^#[0-9a-fA-F]{6}$/.test(c.trim());

/// A role's colour, if it has a good one.
export const roleColour = (r: CustomRole | undefined) => (r?.colour && isColour(r.colour) ? r.colour : undefined);

/// A role held, as a pill of its colour; with a cross when it may be taken off.
export function RolePill({ role, onRemove }: { role: CustomRole; onRemove?: () => void }) {
  const style = { "--role": roleColour(role) ?? "var(--muted)" } as React.CSSProperties;
  return onRemove ? (
    <button className="role-pill removable" style={style} onClick={onRemove} title={`take ${role.name} off`}>
      {role.name} <span aria-hidden>×</span>
    </button>
  ) : (
    <span className="role-pill" style={style}>
      {role.name}
    </span>
  );
}

interface Form {
  id: number;
  name: string;
  colour: string;
  base: Role;
  perms: Permission[];
  /// The booru pages it names itself; null: those its rank may open.
  pages: string[] | null;
  sees: SeesLevel | "";
  hide: string;
}

const blank = (): Form => ({ id: 0, name: "", colour: ROLE_COLOURS[2], base: "user", perms: ["search_for_and_fetch_files"], pages: null, sees: "", hide: "" });

const formOf = (r: CustomRole): Form => ({
  id: r.id,
  name: r.name,
  colour: r.colour ?? "",
  base: r.base,
  perms: [...r.permissions],
  pages: r.pages ? [...r.pages] : null,
  sees: r.sees?.level ?? "",
  hide: r.sees?.hide.join(", ") ?? "",
});

function roleOf(f: Form): CustomRole {
  const hide = f.hide
    .split(",")
    .map((t) => t.trim())
    .filter(Boolean);
  // tags of its own to hide with no level chosen: on top of its rank's
  const sees = f.sees ? { level: f.sees, hide } : hide.length > 0 ? { level: SEES_OF[f.base] ?? "users", hide } : null;
  return { id: f.id, name: f.name.trim(), colour: f.colour.trim() || null, base: f.base, permissions: f.perms, pages: f.pages, sees };
}

export default function RolesCard({
  info,
  users,
  owner,
  run,
}: {
  info: RolesInfo;
  users: UserInfo[];
  /// Whether the caller is the owner (only the owner makes admin-rank roles).
  owner: boolean;
  run: (f: () => Promise<unknown>, done?: string) => void;
}) {
  const client = useClient();
  const [form, setForm] = useState<Form | null>(null);
  const [confirm, setConfirm] = useState<number | null>(null);
  const order = info.roles.map((r) => r.id);
  const set = (patch: Partial<Form>) => form && setForm({ ...form, ...patch });
  const badColour = !!form && form.colour.trim() !== "" && !isColour(form.colour);
  const move = (at: number, to: number) => {
    const next = [...order];
    [next[at], next[to]] = [next[to], next[at]];
    run(() => client.orderRoles(next), `moved ${info.roles[at].name} ${to < at ? "up" : "down"}`);
  };
  return (
    <section className="card keys-list roles-card">
      <div className="section-head">
        <h3>roles</h3>
        <span className="muted">{info.roles.length}</span>
        <span className="spacer" />
        {info.may_edit && !form && (
          <button className="small" onClick={() => setForm(blank())}>
            new role
          </button>
        )}
      </div>
      <p className="muted small-note roles-note">
        Roles are ranked, highest first: an account may hold several, and the highest one it holds decides what it may do, which booru pages it may open, what it sees and its colour. Each stands at a built-in rank (user, moderator or admin), which says whom it may manage, and never goes above a role of a higher rank. The owner stands above them all. Give roles in the account's row.
      </p>
      {info.roles.length === 0 && !form && <p className="muted keys-empty">no roles of your own yet</p>}
      <ul className="key-rows">
        {info.roles.map((r, at) => {
          if (form?.id === r.id) return null;
          const may = info.may_edit && (owner || r.base !== "admin");
          const holders = users.filter((u) => (u.custom_roles ?? []).includes(r.id) || u.custom_role === r.id).length;
          // moved within its rank only: the server holds to it too
          const up = at > 0 && info.roles[at - 1].base === r.base;
          const down = at + 1 < info.roles.length && info.roles[at + 1].base === r.base;
          const all = r.permissions.length >= PERMISSIONS.length;
          const pages = r.pages === null ? "the pages its rank may open" : r.pages.length === 0 ? "no booru pages" : `pages: ${r.pages.join(", ")}`;
          const sees = !r.sees ? "sees what its rank sees" : `sees ${SEES.find((s) => s[0] === r.sees!.level)?.[1] ?? r.sees.level}${r.sees.hide.length ? `, never files tagged ${r.sees.hide.join(", ")}` : ""}`;
          return (
            <li key={r.id} className="key-row">
              <div className="key-head">
                <span className="muted role-rank">{at + 1}</span>
                <span className="role-dot" style={{ background: roleColour(r) ?? "var(--muted)" }} />
                <b style={{ color: roleColour(r) }}>{r.name}</b>
                <span className="muted small-note">
                  at {BASES.find((b) => b[0] === r.base)?.[1] ?? "a user's"} rank · {holders} account{holders === 1 ? "" : "s"}
                </span>
                <span className="spacer" />
                {may &&
                  (confirm === r.id ? (
                    <>
                      <button className="small danger" onClick={() => (setConfirm(null), run(() => client.deleteRole(r.id), `removed the role ${r.name}`))}>
                        remove for good
                      </button>
                      <button className="small link" onClick={() => setConfirm(null)}>
                        keep
                      </button>
                    </>
                  ) : (
                    <>
                      {up && (
                        <button className="small" onClick={() => move(at, at - 1)}>
                          move up
                        </button>
                      )}
                      {down && (
                        <button className="small" onClick={() => move(at, at + 1)}>
                          move down
                        </button>
                      )}
                      <button className="small" onClick={() => setForm(formOf(r))}>
                        change
                      </button>
                      <button className="small" onClick={() => setConfirm(r.id)}>
                        remove
                      </button>
                    </>
                  ))}
              </div>
              <div className="key-perms">
                {r.permissions.length === 0 ? (
                  <span className="chip muted">may do nothing</span>
                ) : all ? (
                  <span className="chip warn">may do everything</span>
                ) : (
                  PERMISSIONS.filter((p) => r.permissions.includes(p.id)).map((p) => (
                    <span key={p.id} className="chip">
                      {p.label}
                    </span>
                  ))
                )}
              </div>
              <p className="muted small-note">
                {pages} · {sees}
              </p>
            </li>
          );
        })}
      </ul>
      {form && (
        <div className="role-form">
          <h4>{form.id === 0 ? "new role" : "change the role"}</h4>
          <label>
            name
            <input value={form.name} onChange={(e) => set({ name: e.target.value })} placeholder="e.g. tagger, trusted, junior moderator" autoComplete="off" />
          </label>
          <span className="field-label">colour</span>
          <div className="role-swatches">
            {ROLE_COLOURS.map((c) => (
              <button key={c} className={"role-swatch" + (form.colour.toLowerCase() === c ? " chosen" : "")} style={{ background: c }} onClick={() => set({ colour: c })} title={c} />
            ))}
          </div>
          <div className="role-colour-row">
            <input className="role-colour" value={form.colour} onChange={(e) => set({ colour: e.target.value })} placeholder="#rrggbb" />
            <button className="small link" onClick={() => set({ colour: "" })}>
              no colour
            </button>
            <span className="role-dot" style={{ background: isColour(form.colour) ? form.colour : "var(--muted)" }} />
            <b style={{ color: isColour(form.colour) ? form.colour : undefined }}>{form.name.trim() || "new role"}</b>
          </div>
          {badColour && <p className="error">a colour is # and six hex digits, like #3498db</p>}
          <label>
            its rank (whom it may manage, and what it is counted as wherever a rank is asked)
            <Select value={form.base} onChange={(e) => set({ base: e.target.value as Role })}>
              {BASES.filter((b) => owner || b[0] !== "admin").map((b) => (
                <option key={b[0]} value={b[0]}>
                  {b[1]}
                </option>
              ))}
            </Select>
          </label>
          <span className="field-label">what it may do</span>
          <div className="role-perms">
            {PERMISSIONS.map((p) => (
              <label key={p.id} className="inline perm">
                <input type="checkbox" checked={form.perms.includes(p.id)} onChange={(e) => set({ perms: e.target.checked ? [...form.perms, p.id] : form.perms.filter((x) => x !== p.id) })} />
                <span>
                  {p.label}
                  <span className="muted small-note">{p.detail}</span>
                </span>
              </label>
            ))}
          </div>
          <span className="field-label">the booru pages it may open</span>
          <label className="inline">
            <input type="checkbox" checked={form.pages === null} onChange={(e) => set({ pages: e.target.checked ? null : info.pages.map((p) => p[0]) })} />
            those its rank may open
          </label>
          {form.pages !== null && (
            <div className="role-perms">
              {info.pages.map(([id, label]) => (
                <label key={id} className="inline">
                  <input type="checkbox" checked={form.pages!.includes(id)} onChange={(e) => set({ pages: e.target.checked ? [...form.pages!, id] : form.pages!.filter((x) => x !== id) })} />
                  {label}
                </label>
              ))}
            </div>
          )}
          <label>
            what it may see (whose content rules apply)
            <Select value={form.sees} onChange={(e) => set({ sees: e.target.value as SeesLevel | "" })}>
              {SEES.map(([v, l]) => (
                <option key={v || "rank"} value={v}>
                  {l}
                </option>
              ))}
            </Select>
          </label>
          <label>
            never show it files tagged (optional, commas between)
            <input value={form.hide} onChange={(e) => set({ hide: e.target.value })} placeholder="e.g. private, rating:explicit" />
          </label>
          <div className="role-form-actions">
            <button
              className="primary"
              disabled={!form.name.trim() || badColour}
              onClick={() => {
                const made = roleOf(form);
                run(() => client.saveRole(made), form.id === 0 ? `made the role ${made.name}` : `saved the role ${made.name}`);
                setForm(null);
              }}
            >
              {form.id === 0 ? "make the role" : "save"}
            </button>
            <button className="link" onClick={() => setForm(null)}>
              cancel
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
