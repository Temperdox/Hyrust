import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ReportAction } from "../api/bindings/ReportAction";
import type { ReportUser } from "../api/bindings/ReportUser";
import { useClient } from "../api/context";
import { namespaceClass } from "./tags";

/// Posts people reported on the booru. The list is of the accounts with
/// reports waiting, not of the posts, so it stays short; opening one shows
/// what that account reported as a grid that can be searched by tags. The
/// picked posts are removed (sent to the trash), hidden from that account
/// alone, or the reports dismissed. Every one of those is in the audit log
/// and can be undone there.
///
/// Stream mode does not reach in here: a reviewer has to see what was
/// reported, so nothing in this card is blurred or hidden, and the search
/// suggests only tags the reported posts carry, counted among them alone.
export default function ReportsCard({ onStatus }: { onStatus: (s: string) => void }) {
  const client = useClient();
  // Not everyone may review: a refusal just means the card stays away.
  const users = useQuery({ queryKey: ["reports"], queryFn: () => client.reportUsers(), retry: false });
  const [open, setOpen] = useState<number | null>(null);
  if (!users.data) return null;
  const total = users.data.reduce((n, u) => n + u.count, 0);
  return (
    <section className={"card keys-list reports-card" + (total > 0 ? " attention" : "")}>
      <div className="section-head">
        <h3>post review</h3>
        <span className="muted">{total}</span>
      </div>
      {users.data.length === 0 && <p className="muted keys-empty">no reported posts are waiting</p>}
      <ul className="key-rows">
        {users.data.map((u) => (
          <li key={u.user} className="key-row">
            <button className="report-user" aria-expanded={open === u.user} onClick={() => setOpen(open === u.user ? null : u.user)}>
              <b>{u.user_name}</b>
              <span className="muted small-note">
                {u.count} reported {u.count === 1 ? "post" : "posts"}, the newest {new Date(Number(u.newest_ms)).toLocaleString()}
              </span>
              <span className="spacer" />
              <span className="muted small-note">{open === u.user ? "close" : "review"}</span>
            </button>
            {open === u.user && <Reported user={u} onStatus={onStatus} />}
          </li>
        ))}
      </ul>
    </section>
  );
}

function Reported({ user, onStatus }: { user: ReportUser; onStatus: (s: string) => void }) {
  const client = useClient();
  const qc = useQueryClient();
  const [typed, setTyped] = useState("");
  const [q, setQ] = useState("");
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const posts = useQuery({ queryKey: ["reported-posts", user.user, q], queryFn: () => client.reportedPosts(user.user, q), placeholderData: (was) => was });
  // What is no longer listed is no longer picked.
  useEffect(() => {
    if (!posts.data) return;
    const here = new Set(posts.data.map((p) => p.file));
    setPicked((was) => (Array.from(was).every((f) => here.has(f)) ? was : new Set(Array.from(was).filter((f) => here.has(f)))));
  }, [posts.data]);
  const resolve = useMutation({
    mutationFn: (action: ReportAction) => client.resolveReports(user.user, { files: Array.from(picked), action }),
    onSuccess: (r, action) => {
      setError(null);
      setPicked(new Set());
      const n = `${r.files} ${r.files === 1 ? "post" : "posts"}`;
      onStatus(action === "remove" ? `removed ${n}` : action === "blacklist" ? `hid ${n} from ${user.user_name}` : `dismissed ${n}`);
      void qc.invalidateQueries({ queryKey: ["reports"] });
      void qc.invalidateQueries({ queryKey: ["reported-posts"] });
      void qc.invalidateQueries({ queryKey: ["audit"] });
    },
    onError: (e) => setError((e as Error).message),
  });
  const list = posts.data ?? [];
  // Suggestions: the tags on everything this account reported (not only
  // what the search shows now), each counted among those posts.
  const everything = useQuery({ queryKey: ["reported-posts", user.user, ""], queryFn: () => client.reportedPosts(user.user, "") });
  const ids = useMemo(() => (everything.data ?? []).map((p) => p.file), [everything.data]);
  const tags = useQuery({
    queryKey: ["tags-summary", "reported", ids.join(",")],
    queryFn: () => client.tagsSummary(ids, null, 5000, true),
    enabled: ids.length > 0,
  });
  const [focused, setFocused] = useState(false);
  // The word being typed is the last one; a leading - leaves posts out.
  const cut = typed.lastIndexOf(" ") + 1;
  const word = typed.slice(cut);
  const negative = word.startsWith("-");
  const prefix = word.replace(/^-/, "").toLowerCase().replace(/_/g, " ");
  const hits = useMemo(() => {
    if (!prefix) return [];
    const starts = (t: string) => t.startsWith(prefix) || t.slice(t.indexOf(":") + 1).startsWith(prefix);
    return (tags.data ?? [])
      .filter((t) => starts(t.tag.toLowerCase()))
      .sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag))
      .slice(0, 12);
  }, [tags.data, prefix]);
  const pick = (tag: string) => setTyped(typed.slice(0, cut) + (negative ? "-" : "") + tag.replace(/ /g, "_") + " ");
  const toggle = (f: number) =>
    setPicked((was) => {
      const next = new Set(was);
      if (!next.delete(f)) next.add(f);
      return next;
    });
  const none = picked.size === 0 || resolve.isPending;
  return (
    <div className="reported">
      <form
        className="reported-bar"
        onSubmit={(e) => {
          e.preventDefault();
          setQ(typed.trim());
        }}
      >
        <span className="reported-search">
          <input
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            onFocus={() => setFocused(true)}
            onBlur={() => setTimeout(() => setFocused(false), 150)}
            placeholder={`search ${user.user_name}'s reported posts by tags`}
            aria-label="search the reported posts by tags"
            autoComplete="off"
          />
          {focused && hits.length > 0 && (
            <ul className="suggestions">
              {hits.map((h) => (
                <li key={h.tag} className={namespaceClass(h.tag)} onMouseDown={(e) => e.preventDefault()} onClick={() => pick(h.tag)}>
                  <span className={"tag" + (negative ? " neg" : "")}>
                    {negative ? "-" : ""}
                    {h.tag}
                  </span>
                  <span className="count" title="of the reported posts">
                    ({h.count})
                  </span>
                </li>
              ))}
            </ul>
          )}
        </span>
        <button className="small" type="submit">
          search
        </button>
        {q && (
          <button
            className="small"
            type="button"
            onClick={() => {
              setTyped("");
              setQ("");
            }}
          >
            show all
          </button>
        )}
        <span className="spacer" />
        <button className="small" type="button" disabled={list.length === 0} onClick={() => setPicked(picked.size === list.length ? new Set() : new Set(list.map((p) => p.file)))}>
          {picked.size === list.length && list.length > 0 ? "pick none" : "pick all"}
        </button>
      </form>
      {list.length === 0 && <p className="muted keys-empty">{posts.isLoading ? "loading" : q ? "none of the reported posts match" : "nothing left to review"}</p>}
      <div className="reported-grid">
        {list.map((p) => (
          <button key={p.file} type="button" className={"reported-post" + (picked.has(p.file) ? " picked" : "")} aria-pressed={picked.has(p.file)} title={p.reason || "no reason given"} onClick={() => toggle(p.file)}>
            <img src={client.thumbnailUrl(p.file)} alt={`post ${p.file}`} loading="lazy" />
            <span className="reported-why">{p.reason || <i>no reason given</i>}</span>
            <a className="reported-open" href={client.contentUrl(p.file)} target="_blank" rel="noreferrer" onClick={(e) => e.stopPropagation()} title="open the file in a new tab">
              open
            </a>
          </button>
        ))}
      </div>
      {error && <p className="error">{error}</p>}
      <div className="reported-acts">
        <span className="muted small-note">{picked.size} picked</span>
        <span className="spacer" />
        <button className="small" disabled={none} title="leave the posts as they are and clear the reports" onClick={() => resolve.mutate("dismiss")}>
          dismiss
        </button>
        <button className="small primary" disabled={none} title={`hide the posts from ${user.user_name} and nobody else`} onClick={() => resolve.mutate("blacklist")}>
          blacklist for {user.user_name}
        </button>
        <button className="small danger" disabled={none} title="send the posts to the trash: gone for everyone" onClick={() => resolve.mutate("remove")}>
          remove
        </button>
      </div>
    </div>
  );
}
