export function namespaceOf(tag: string): string {
  const i = tag.indexOf(":");
  return i <= 0 ? "" : tag.slice(0, i);
}

/** CSS class for a tag: `ns ns-<namespace>` or `ns-none`. */
export function namespaceClass(tag: string): string {
  const ns = namespaceOf(tag);
  if (!ns) return "ns-none";
  return "ns ns-" + ns.replace(/[^a-z0-9]/g, "_");
}

export function formatSize(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

export function formatDuration(ms: number): string {
  const s = Math.round(ms / 1000);
  const m = Math.floor(s / 60);
  return `${m}:${String(s % 60).padStart(2, "0")}`;
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

// The booru order: who made it, who is in it, what it is from, what they
// are, everything else, then the tags about the file and where it came from.
const NAMESPACE_RANK: Record<string, number> = {
  creator: 0,
  artist: 0,
  character: 1,
  series: 2,
  copyright: 2,
  fandom: 2,
  species: 3,
  "": 5,
  meta: 6,
  media: 6,
  source: 7,
};

export function namespaceRank(ns: string): number {
  return NAMESPACE_RANK[ns] ?? 4;
}

/** Booru-style order: creator, character, series, species, other namespaces, plain tags, meta, source; alphabetical within each. */
export function compareTagsDefault(a: string, b: string): number {
  const na = namespaceOf(a);
  const nb = namespaceOf(b);
  const ra = namespaceRank(na);
  const rb = namespaceRank(nb);
  if (ra !== rb) return ra - rb;
  if (na !== nb) return collator.compare(na, nb);
  return collator.compare(a, b);
}

/** Hydrus-style sort for a tag list: namespaced tags after unnamespaced, then alphabetical. */
export function compareTags(a: string, b: string): number {
  const na = namespaceOf(a);
  const nb = namespaceOf(b);
  if (!na !== !nb) return na ? 1 : -1;
  if (na !== nb) return collator.compare(na, nb);
  return collator.compare(a, b);
}
