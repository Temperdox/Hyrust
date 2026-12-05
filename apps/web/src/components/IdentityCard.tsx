import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { IdentitySettings } from "../api/bindings/IdentitySettings";
import type { Role } from "../api/bindings/Role";
import type { RoleMap } from "../api/bindings/RoleMap";
import { useClient } from "../api/context";

/// The owner's choice of where accounts may come from besides signing up
/// here: a trusted reverse proxy's headers, an OpenID Connect provider,
/// and services that push accounts through the sync API. Whoever controls
/// these controls who is an admin, so only the owner sees this card.

const list = (v: string[]) => v.join(", ");
const unlist = (s: string) =>
  s
    .split(",")
    .map((x) => x.trim())
    .filter(Boolean);

function RoleMapFields({ value, onChange, what }: { value: RoleMap; onChange: (m: RoleMap) => void; what: string }) {
  return (
    <div className="role-map">
      <label>
        admins: {what}
        <input value={list(value.admins)} onChange={(e) => onChange({ ...value, admins: unlist(e.target.value) })} placeholder="e.g. hyrust-admins" />
      </label>
      <label>
        moderators: {what}
        <input value={list(value.moderators)} onChange={(e) => onChange({ ...value, moderators: unlist(e.target.value) })} placeholder="e.g. hyrust-mods" />
      </label>
      <label>
        users: {what}
        <input value={list(value.users)} onChange={(e) => onChange({ ...value, users: unlist(e.target.value) })} placeholder="e.g. family, friends" />
      </label>
      <label className="inline">
        <input type="checkbox" checked={value.require_group} onChange={(e) => onChange({ ...value, require_group: e.target.checked })} />
        refuse people in none of these groups (otherwise they are users)
      </label>
    </div>
  );
}

export default function IdentityCard({ onStatus }: { onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const current = useQuery({ queryKey: ["identity"], queryFn: () => client.identitySettings() });
  const [draft, setDraft] = useState<IdentitySettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const save = useMutation({
    mutationFn: (s: IdentitySettings) => client.setIdentitySettings(s),
    onSuccess: () => {
      setDraft(null);
      setError(null);
      onStatus("sign-in services saved");
      void qc.invalidateQueries({ queryKey: ["identity"] });
      void qc.invalidateQueries({ queryKey: ["auth-config"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  if (!current.data) return null;
  const s = draft ?? current.data;
  const set = (patch: Partial<IdentitySettings>) => setDraft({ ...s, ...patch });
  const proxy = s.proxy;
  const oidc = s.oidc;
  const callback = `${oidc.public_url || window.location.origin}/api/v1/auth/oidc/callback`;

  return (
    <section className="card keys-form identity-card">
      <h3>sign-in services</h3>
      <p className="muted small-note">
        Let another service decide who people are and what role they have. Accounts it vouches for appear in the list with their source; their roles change
        there, not here. Nobody becomes owner this way.
      </p>

      <h4>OpenID Connect</h4>
      <label className="inline">
        <input type="checkbox" checked={oidc.enabled} onChange={(e) => set({ oidc: { ...oidc, enabled: e.target.checked } })} />
        offer single sign-on (Authentik, Keycloak, Authelia, Zitadel, Google …)
      </label>
      <label>
        issuer
        <input value={oidc.issuer} onChange={(e) => set({ oidc: { ...oidc, issuer: e.target.value } })} placeholder="https://auth.example.net/application/o/hyrust" />
      </label>
      <div className="two-col">
        <label>
          client id
          <input value={oidc.client_id} onChange={(e) => set({ oidc: { ...oidc, client_id: e.target.value } })} />
        </label>
        <label>
          client secret
          <input
            type="password"
            value={oidc.client_secret}
            onChange={(e) => set({ oidc: { ...oidc, client_secret: e.target.value } })}
            placeholder={oidc.has_secret ? "stored; type to replace" : ""}
            autoComplete="off"
          />
        </label>
      </div>
      <label>
        this server's public URL
        <input value={oidc.public_url} onChange={(e) => set({ oidc: { ...oidc, public_url: e.target.value } })} placeholder={window.location.origin} />
      </label>
      <label>
        the booru's public URL <span className="muted small-note">(for single sign-on on the booru too)</span>
        <input value={oidc.booru_url} onChange={(e) => set({ oidc: { ...oidc, booru_url: e.target.value } })} placeholder="https://booru.example.net" />
      </label>
      <p className="muted small-note">
        Register {oidc.booru_url ? "these redirect URIs" : "this redirect URI"} with the provider: <code>{callback}</code>
        {oidc.booru_url && (
          <>
            {" "}
            and <code>{`${oidc.booru_url.replace(/\/+$/, "")}/auth/oidc/callback`}</code>
          </>
        )}
      </p>
      <div className="two-col">
        <label>
          name claim
          <input value={oidc.username_claim} onChange={(e) => set({ oidc: { ...oidc, username_claim: e.target.value } })} />
        </label>
        <label>
          groups claim
          <input value={oidc.groups_claim} onChange={(e) => set({ oidc: { ...oidc, groups_claim: e.target.value } })} />
        </label>
      </div>
      <div className="two-col">
        <label>
          scopes
          <input value={oidc.scopes} onChange={(e) => set({ oidc: { ...oidc, scopes: e.target.value } })} />
        </label>
        <label>
          button label
          <input value={oidc.label} onChange={(e) => set({ oidc: { ...oidc, label: e.target.value } })} />
        </label>
      </div>
      <RoleMapFields value={oidc.roles} onChange={(roles) => set({ oidc: { ...oidc, roles } })} what="groups" />
      <details>
        <summary className="muted small-note">provider on a private CA</summary>
        <textarea
          rows={4}
          value={oidc.ca_pem}
          onChange={(e) => set({ oidc: { ...oidc, ca_pem: e.target.value } })}
          placeholder="-----BEGIN CERTIFICATE-----"
          spellCheck={false}
        />
      </details>

      <h4>trusted proxy headers</h4>
      <label className="inline">
        <input type="checkbox" checked={proxy.enabled} onChange={(e) => set({ proxy: { ...proxy, enabled: e.target.checked } })} />
        believe a reverse proxy that has already signed people in
      </label>
      <label>
        proxy addresses (IPs or CIDR ranges)
        <input value={list(proxy.trusted)} onChange={(e) => set({ proxy: { ...proxy, trusted: unlist(e.target.value) } })} placeholder="127.0.0.1, 172.16.0.0/12" />
      </label>
      <div className="two-col">
        <label>
          user header
          <input value={proxy.user_header} onChange={(e) => set({ proxy: { ...proxy, user_header: e.target.value } })} />
        </label>
        <label>
          groups header
          <input value={proxy.groups_header} onChange={(e) => set({ proxy: { ...proxy, groups_header: e.target.value } })} />
        </label>
      </div>
      <p className="muted small-note">Only list the proxy itself: anyone who can connect from these addresses can claim to be anyone.</p>
      <RoleMapFields value={proxy.roles} onChange={(roles) => set({ proxy: { ...proxy, roles } })} what="groups" />

      <h4>role sync</h4>
      <p className="muted small-note">
        A service with its own user list pushes accounts and roles to <code>POST /api/v1/accounts/sync</code> with an access key registered here.
      </p>
      {s.sync.map((src, i) => (
        <div key={i} className="sync-row">
          <input value={src.name} onChange={(e) => set({ sync: s.sync.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)) })} placeholder="name" />
          <input
            value={src.key_prefix}
            onChange={(e) => set({ sync: s.sync.map((x, j) => (j === i ? { ...x, key_prefix: e.target.value } : x)) })}
            placeholder="key prefix (8)"
            className="mono"
          />
          <select value={src.max_role} onChange={(e) => set({ sync: s.sync.map((x, j) => (j === i ? { ...x, max_role: e.target.value as Role } : x)) })}>
            <option value="user">up to user</option>
            <option value="moderator">up to moderator</option>
            <option value="admin">up to admin</option>
          </select>
          <button className="small link" onClick={() => set({ sync: s.sync.filter((_, j) => j !== i) })}>
            remove
          </button>
        </div>
      ))}
      <button className="small" onClick={() => set({ sync: [...s.sync, { name: "", key_prefix: "", max_role: "user" }] })}>
        add a sync source
      </button>

      <button className="primary" disabled={!draft || save.isPending} onClick={() => save.mutate(s)}>
        save sign-in services
      </button>
      {error && <p className="error">{error}</p>}
    </section>
  );
}
