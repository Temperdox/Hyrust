// Stream mode's tag lists, read with e621's search syntax
// (e621.net/wiki_pages/e621:cheatsheet): tags separated by spaces,
// underscores for the spaces inside a tag, `-tag` not, `~tag` or, `*`
// wildcards, and `( … )` groups, which can be prefixed (`-( … )`,
// `~( … )`) and nested up to ten deep. Inside a group the rules are
// e621's exactly: every plain tag must be there, at least one `~` tag if
// any, no `-` tag.
//
// One difference, kept on purpose: at the top of a line each item counts
// on its own, the way a list of tags to hide is meant ("a b" hides files
// with a or with b), and a top-level `-tag` spares files from the line.
// Wrap tags in parentheses to need all of them: `( a b )`.
//
// e621 wants a space after `(` and before `)`, so a tag such as
// `name_(series)` is not taken for a group. Here a bracket stuck to a tag
// is split off only when the tag's own brackets do not balance it, so
// `(a b)` works too and `name_(series)` stays one tag.

export type Op = "" | "-" | "~";
export type Node = { kind: "tag"; tag: string } | { kind: "group"; items: Item[] };
export interface Item {
  op: Op;
  node: Node;
}

const MAX_DEPTH = 10;

function count(s: string, c: string): number {
  let n = 0;
  for (const ch of s) if (ch === c) n++;
  return n;
}

export interface Token {
  text: string;
  /// Offset of the token in the text it came from.
  start: number;
}

const BRACKETS = new Set(["(", "-(", "~(", ")"]);

/// Splits text into tags and bracket tokens ("(", "-(", "~(", ")"), each
/// with where it sits, so an editor can mark them.
export function tokenSpans(text: string): Token[] {
  const out: Token[] = [];
  const re = /\S+/g;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    let raw = m[0];
    let start = m.index;
    // An opening bracket at the front, with or without a prefix, that the
    // token's own closing brackets do not account for.
    for (;;) {
      const b = /^([-~]?)\(/.exec(raw);
      if (!b || count(raw, "(") <= count(raw, ")")) break;
      out.push({ text: b[1] + "(", start });
      raw = raw.slice(b[0].length);
      start += b[0].length;
    }
    let trail = 0;
    while (raw.endsWith(")") && count(raw, ")") > count(raw, "(")) {
      trail++;
      raw = raw.slice(0, -1);
    }
    if (raw) out.push({ text: raw, start });
    for (let i = 0; i < trail; i++) out.push({ text: ")", start: start + raw.length + i });
  }
  return out;
}

export function tokenize(line: string): string[] {
  return tokenSpans(line).map((t) => t.text);
}

/// Where each tag sits in the text, its `-`/`~` prefix left out.
export function tagSpans(text: string): { start: number; end: number; tag: string }[] {
  const out: { start: number; end: number; tag: string }[] = [];
  for (const t of tokenSpans(text)) {
    if (BRACKETS.has(t.text)) continue;
    const prefixed = (t.text[0] === "-" || t.text[0] === "~") && t.text.length > 1;
    const start = t.start + (prefixed ? 1 : 0);
    out.push({ start, end: t.start + t.text.length, tag: t.text.slice(prefixed ? 1 : 0) });
  }
  return out;
}

/// A line as a group of items. A stray `)` is ignored and an unclosed `(`
/// closes at the end of the line; groups deeper than ten are flattened.
export function parse(line: string): Item[] {
  const tokens = tokenize(line);
  let i = 0;
  function items(depth: number): Item[] {
    const out: Item[] = [];
    while (i < tokens.length) {
      const t = tokens[i++]!;
      if (t === ")") {
        if (depth > 0) return out;
        continue;
      }
      if (t === "(" || t === "-(" || t === "~(") {
        const op = (t.length === 2 ? t[0] : "") as Op;
        const inner = items(depth + 1);
        if (depth + 1 > MAX_DEPTH) out.push(...inner);
        else if (inner.length > 0) out.push({ op, node: { kind: "group", items: inner } });
        continue;
      }
      let op: Op = "";
      let tag = t;
      if ((t[0] === "-" || t[0] === "~") && t.length > 1) {
        op = t[0] as Op;
        tag = t.slice(1);
      }
      out.push({ op, node: { kind: "tag", tag } });
    }
    return out;
  }
  return items(0);
}

/// The searches a tag needs: as written, and with its underscores read as
/// spaces (Hydrus keeps spaces; a tag that really has underscores still
/// matches).
export function variants(tag: string): string[] {
  return [...new Set([tag, tag.replace(/_/g, " ")])];
}

/// Every tag a parsed line mentions.
export function tagsOf(items: Item[]): string[] {
  const out: string[] = [];
  const walk = (list: Item[]) => {
    for (const it of list) {
      if (it.node.kind === "tag") out.push(it.node.tag);
      else walk(it.node.items);
    }
  };
  walk(items);
  return [...new Set(out)];
}

/// Whether a line needs the set of every file: a line or group of only
/// `-` items has nothing else to take them from.
export function needsAll(items: Item[]): boolean {
  if (items.length > 0 && items.every((it) => it.op === "-")) return true;
  return items.some((it) => it.node.kind === "group" && needsAll(it.node.items));
}

/// The files a line catches, given each tag's files and (when `needsAll`)
/// every file.
export function evaluate(items: Item[], files: (tag: string) => Set<number>, all: Set<number>): Set<number> {
  const node = (n: Node): Set<number> => (n.kind === "tag" ? files(n.tag) : group(n.items));
  // e621's rules: all plain items, any `~` item, no `-` item.
  const group = (list: Item[]): Set<number> => {
    let acc: Set<number> | null = null;
    const and = (s: Set<number>) => {
      acc = acc === null ? new Set(s) : new Set([...acc].filter((id) => s.has(id)));
    };
    for (const it of list) if (it.op === "") and(node(it.node));
    const ors = list.filter((it) => it.op === "~");
    if (ors.length > 0) {
      const any = new Set<number>();
      for (const it of ors) for (const id of node(it.node)) any.add(id);
      and(any);
    }
    let out: Set<number> = acc ?? new Set(all);
    for (const it of list) {
      if (it.op !== "-") continue;
      const not = node(it.node);
      out = new Set([...out].filter((id) => !not.has(id)));
    }
    return out;
  };
  // The top of a line: any item catches, `-` items spare.
  const caught = new Set<number>();
  const plain = items.filter((it) => it.op !== "-");
  if (plain.length === 0) for (const id of all) caught.add(id);
  for (const it of plain) for (const id of node(it.node)) caught.add(id);
  for (const it of items) {
    if (it.op !== "-") continue;
    for (const id of node(it.node)) caught.delete(id);
  }
  return caught;
}
