import { useEffect, useMemo, useState } from "react";
import type { QueryBody } from "../api/bindings/QueryBody";
import type { SubscriptionBody } from "../api/bindings/SubscriptionBody";
import type { SubscriptionInfo } from "../api/bindings/SubscriptionInfo";
import { toBody } from "./SubscriptionsPage";

/// A collection as it travels between people: the site it is for and what
/// it follows there, with the limits and tags that go with it. Nothing of
/// the sender's library goes along: no history, no record of what was seen,
/// no network route.
export type SharedCollection = {
  hyrust: "collection";
  version: 1;
  name: string;
  /// The site, by the name of its downloader.
  site: string;
  queries: { text: string; name: string; tags: string[] }[];
  check_period_secs: number;
  initial_file_limit: number;
  periodic_file_limit: number;
  /// Tags given to every file of the collection.
  tags: string[];
};

const MAX_QUERIES = 5000;

export function shareOf(s: SubscriptionInfo): SharedCollection {
  return {
    hyrust: "collection",
    version: 1,
    name: s.name,
    site: s.gug,
    queries: s.queries.map((q) => ({ text: q.text, name: q.name, tags: q.tags })),
    check_period_secs: s.check_period_secs,
    initial_file_limit: s.initial_file_limit,
    periodic_file_limit: s.periodic_file_limit,
    tags: s.params.tags,
  };
}

/// Save a collection as a file the browser downloads.
export function exportCollection(s: SubscriptionInfo) {
  const blob = new Blob([JSON.stringify(shareOf(s), null, 2) + "\n"], { type: "application/json" });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = `${s.name.replace(/[^\p{L}\p{N} _.-]+/gu, "_").trim() || "collection"}.hyrust-collection.json`;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
}

const text = (v: unknown, max: number) => (typeof v === "string" ? v.trim().slice(0, max) : "");
const count = (v: unknown, fallback: number) => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? Math.floor(v) : fallback);
const tagsOf = (v: unknown) => (Array.isArray(v) ? v.map((t) => text(t, 200)).filter(Boolean).slice(0, 200) : []);

/// Read a collection file. Throws, in words for the person, when it is not one.
export function parseCollection(raw: string): SharedCollection {
  let j: Record<string, unknown>;
  try {
    j = JSON.parse(raw) as Record<string, unknown>;
  } catch {
    throw new Error("that file is not a Hyrust collection (it is not JSON)");
  }
  if (!j || j.hyrust !== "collection" || !Array.isArray(j.queries)) throw new Error("that file is not a Hyrust collection");
  if (typeof j.version === "number" && j.version > 1) throw new Error("that collection was made by a newer Hyrust; update this one to import it");
  const site = text(j.site, 200);
  if (!site) throw new Error("that collection does not say which site it is for");
  const seen = new Set<string>();
  const queries: SharedCollection["queries"] = [];
  for (const q of j.queries as Record<string, unknown>[]) {
    const t = text(q?.text, 1000);
    if (!t || seen.has(t.toLowerCase())) continue;
    seen.add(t.toLowerCase());
    queries.push({ text: t, name: text(q?.name, 200), tags: tagsOf(q?.tags) });
    if (queries.length >= MAX_QUERIES) break;
  }
  return {
    hyrust: "collection",
    version: 1,
    name: text(j.name, 100) || "imported collection",
    site,
    queries,
    check_period_secs: count(j.check_period_secs, 0),
    initial_file_limit: count(j.initial_file_limit, 100),
    periodic_file_limit: count(j.periodic_file_limit, 100),
    tags: tagsOf(j.tags),
  };
}

/// The queries of `shared` that `into` does not follow yet.
function newQueries(shared: SharedCollection, into: SubscriptionInfo): QueryBody[] {
  const have = new Set(into.queries.map((q) => q.text.trim().toLowerCase()));
  return shared.queries.filter((q) => !have.has(q.text.toLowerCase())).map((q) => ({ ...q, paused: false }));
}

/// What to do with a collection somebody sent. The file says which site it
/// is for, whatever it was named: it can join one of the collections
/// already kept for that site, or become a collection of its own under a
/// name of the receiver's choosing.
export default function ImportCollectionDialog({
  shared,
  list,
  gugs,
  pending,
  onCancel,
  onMerge,
  onCreate,
}: {
  shared: SharedCollection;
  list: SubscriptionInfo[];
  /// The sites this Hyrust has a working downloader for.
  gugs: string[];
  pending: boolean;
  onCancel: () => void;
  onMerge: (id: number, body: SubscriptionBody, added: number) => void;
  onCreate: (body: SubscriptionBody) => void;
}) {
  const site = gugs.find((g) => g.toLowerCase() === shared.site.toLowerCase()) ?? null;
  const same = useMemo(() => (site ? list.filter((s) => s.gug.toLowerCase() === site.toLowerCase()) : []), [list, site]);
  const [how, setHow] = useState<"merge" | "new">(same.length ? "merge" : "new");
  const [into, setInto] = useState<number | null>(same[0]?.id ?? null);
  const [name, setName] = useState(shared.name);
  const [paused, setPaused] = useState(true);
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
      }
    }
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onCancel]);

  const target = same.find((s) => s.id === into) ?? null;
  const adding = target ? newQueries(shared, target) : [];
  const n = shared.queries.length;
  const plural = (k: number) => `${k.toLocaleString()} quer${k === 1 ? "y" : "ies"}`;

  const go = () => {
    if (!site) return;
    if (how === "merge" && target) {
      const body = toBody(target);
      onMerge(target.id, { ...body, queries: [...body.queries, ...adding] }, adding.length);
    } else {
      onCreate({
        name: name.trim() || shared.name,
        gug: site,
        queries: shared.queries.map((q) => ({ ...q, paused: false })),
        check_period_secs: shared.check_period_secs,
        initial_file_limit: shared.initial_file_limit,
        periodic_file_limit: shared.periodic_file_limit,
        paused,
        params: {
          tags: shared.tags,
          tag_service: null,
          archived: false,
          allow_deleted: false,
          gug: null,
          query: null,
          file_limit: 0,
          parsed_tag_service: null,
          subscription: null,
          query_index: null,
          route: null,
          seen_files: [],
          seen_title: null,
          find_original: null,
          seen_site: null,
        },
      });
    }
  };
  const blocked = !site || pending || (how === "merge" ? !target || adding.length === 0 : !name.trim());

  return (
    <div className="modal" role="presentation" onMouseDown={(e) => e.target === e.currentTarget && onCancel()}>
      <div className="dialog share-dialog" role="dialog" aria-label={`import the collection ${shared.name}`}>
        <div className="dialog-head">
          <strong>import "{shared.name}"</strong>
        </div>
        <p className="muted">
          A collection for <b className="share-site">{site ?? shared.site}</b> with {plural(n)}.
        </p>
        {!site && (
          <p className="error">
            This Hyrust has no working downloader called "{shared.site}", so there is nothing to check it with. Add that downloader first, then import again.
          </p>
        )}
        {site && same.length > 0 && (
          <div className={"share-choice" + (how === "merge" ? " on" : "")}>
            <label className="share-how">
              <input type="radio" name="share-how" checked={how === "merge"} onChange={() => setHow("merge")} /> add it to a collection I already have for{" "}
              {site}
            </label>
            {how === "merge" && (
              <div className="share-list" role="listbox" aria-label={`your ${site} collections`}>
                {same.map((s) => {
                  const fresh = newQueries(shared, s).length;
                  return (
                    <button
                      key={s.id}
                      type="button"
                      role="option"
                      aria-selected={s.id === into}
                      className={"share-pick" + (s.id === into ? " on" : "")}
                      onClick={() => setInto(s.id)}
                    >
                      <span className="share-pick-name">{s.name}</span>
                      <span className="muted">
                        {plural(s.queries.length)} now · {fresh ? `${fresh.toLocaleString()} new` : "nothing new"}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
            {how === "merge" && target && (
              <p className="muted share-note">
                {adding.length
                  ? `${plural(adding.length)} will be added to "${target.name}"${n - adding.length ? `; ${(n - adding.length).toLocaleString()} it already follows are left as they are` : ""}. Its own settings stay.`
                  : `"${target.name}" already follows everything in this collection.`}
              </p>
            )}
          </div>
        )}
        {site && (
          <div className={"share-choice" + (how === "new" ? " on" : "")}>
            <label className="share-how">
              <input type="radio" name="share-how" checked={how === "new"} onChange={() => setHow("new")} /> make it a new collection
            </label>
            {how === "new" && (
              <>
                <label className="share-field">
                  <span className="muted">name</span>
                  <input value={name} maxLength={100} onChange={(e) => setName(e.target.value)} autoFocus onFocus={(e) => e.target.select()} />
                </label>
                <label className="share-how share-paused">
                  <input type="checkbox" checked={paused} onChange={(e) => setPaused(e.target.checked)} /> start it paused, so nothing downloads until I resume it
                </label>
              </>
            )}
          </div>
        )}
        <div className="dialog-actions">
          <span className="spacer" />
          <button onClick={onCancel} disabled={pending}>
            cancel
          </button>
          <button className="primary" onClick={go} disabled={blocked}>
            {pending ? "working…" : how === "merge" ? `add ${plural(adding.length)}` : "create the collection"}
          </button>
        </div>
      </div>
    </div>
  );
}
