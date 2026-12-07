import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ReportAction } from "../api/bindings/ReportAction";
import type { ReportUser } from "../api/bindings/ReportUser";
import { useClient } from "../api/context";
import { namespaceClass } from "./tags";
import TagListInput from "./TagListInput";

/// Posts people reported on the booru. The list is of the accounts with
/// reports waiting, not of the posts, so it stays short; opening one shows
/// what that account reported as a grid that can be searched by tags. The
/// picked posts are deleted (sent to the trash), blocked for that account
/// alone, or the reports dismissed; or tags the reports named are blocked
/// for that account, so it sees no post with one of them. Every one of those is in the audit log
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
  // The tags to block for the account, picked from those its reports named.
  const [blockTags, setBlockTags] = useState<Set<string>>(new Set());
  // Any other tags the reviewer chooses to block for the account.
  const [otherTags, setOtherTags] = useState<string[]>([]);
  const toBlock = useMemo(() => Array.from(new Set([...blockTags, ...otherTags])), [blockTags, otherTags]);
  const resolve = useMutation({
    mutationFn: (action: ReportAction) => client.resolveReports(user.user, { files: Array.from(picked), action, tags: action === "blocktags" ? toBlock : [] }),
    onSuccess: (r, action) => {
      setError(null);
      setPicked(new Set());
      const n = `${r.files} ${r.files === 1 ? "post" : "posts"}`;
      const t = toBlock.join(", ");
      setBlockTags(new Set());
      setOtherTags([]);
      onStatus(action === "remove" ? `deleted ${n}` : action === "blacklist" ? `blocked ${n} for ${user.user_name}` : action === "blocktags" ? `blocked ${t} for ${user.user_name}` : `dismissed ${n}`);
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
  // The tags the picked reports named, the most named first.
  const named = useMemo(() => {
    const count = new Map<string, number>();
    for (const p of list) if (picked.has(p.file)) for (const t of p.tags) count.set(t, (count.get(t) ?? 0) + 1);
    return [...count.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  }, [list, picked]);
  // A tag no picked report names any more is no longer picked to block.
  useEffect(() => {
    const here = new Set(named.map((n) => n[0]));
    setBlockTags((was) => (Array.from(was).every((t) => here.has(t)) ? was : new Set(Array.from(was).filter((t) => here.has(t)))));
  }, [named]);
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
          <button key={p.file} type="button" className={"reported-post" + (picked.has(p.file) ? " picked" : "")} aria-pressed={picked.has(p.file)} title={[p.tags.join(", "), p.reason].filter(Boolean).join(" · ") || "nothing said"} onClick={() => toggle(p.file)}>
            <img src={client.thumbnailUrl(p.file)} alt={`post ${p.file}`} loading="lazy" />
            <span className="reported-why">
              <span className="reported-tags">{p.tags.length > 0 ? p.tags.join(", ") : <i>no tags named</i>}</span>
              {p.reason && <span className="muted">{p.reason}</span>}
            </span>
            <a className="reported-open" href={client.contentUrl(p.file)} target="_blank" rel="noreferrer" onClick={(e) => e.stopPropagation()} title="open the file in a new tab">
              open
            </a>
          </button>
        ))}
      </div>
      {error && <p className="error">{error}</p>}
      {picked.size > 0 && (
        <div className="reported-block" role="group" aria-label={`tags to block for ${user.user_name}`}>
          <span className="muted small-note">
            to block tags for {user.user_name} on the booru: {named.length > 0 ? "pick from the tags the picked reports name, or type any other" : "type any tag"}
          </span>
          <div className="reported-chips">
            {named.map(([t, n]) => (
              <button
                key={t}
                type="button"
                className={"small" + (blockTags.has(t) ? " primary" : "")}
                aria-pressed={blockTags.has(t)}
                onClick={() =>
                  setBlockTags((was) => {
                    const next = new Set(was);
                    if (!next.delete(t)) next.add(t);
                    return next;
                  })
                }
              >
                {t}
                {named.length > 1 && picked.size > 1 ? ` (${n})` : ""}
              </button>
            ))}
          </div>
          <TagListInput stored value={otherTags} onChange={setOtherTags} placeholder="any other tag to block" />
        </div>
      )}
      <div className="reported-acts">
        <span className="muted small-note">{picked.size} picked</span>
        <span className="spacer" />
        <button className="small" disabled={none} title="leave the posts as they are and clear the reports" onClick={() => resolve.mutate("dismiss")}>
          dismiss
        </button>
        <button className="small primary" disabled={none} title={`hide the picked posts from ${user.user_name} on the booru, and nobody else`} onClick={() => resolve.mutate("blacklist")}>
          block {picked.size === 1 ? "this image" : "these images"} for {user.user_name}
        </button>
        <button
          className="small primary"
          disabled={none || toBlock.length === 0}
          title={toBlock.length === 0 ? "pick or type the tags to block above" : `hide every post with ${toBlock.length === 1 ? "this tag" : "one of these tags"} from ${user.user_name} on the booru, and nobody else`}
          onClick={() => resolve.mutate("blocktags")}
        >
          block {toBlock.length === 1 ? "the tag" : toBlock.length > 1 ? `${toBlock.length} tags` : "a tag"} for {user.user_name}
        </button>
        <button className="small danger" disabled={none} title="send the posts to the trash: gone for everyone" onClick={() => resolve.mutate("remove")}>
          delete
        </button>
      </div>
    </div>
  );
}
