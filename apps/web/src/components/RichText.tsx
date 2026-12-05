// Notice markup: a handful of tags inside otherwise plain text, so the
// daemon, plugins and agents can colour and weight parts of a toast
// without ever handing the page HTML. Anything that is not one of these
// tags is text; a stray closing tag is text too.
//
//   <b> <i> <u> <s> <code> <small> <muted>
//   <good> <warn> <bad> <info> <accent>   the state colours
//   <tag>                                 a pill, for names
//   <c=#2fa36b> or <c=warn>               an explicit colour
//   <br> or a newline                     a line break
//   &lt; &gt; &amp;                       a literal < > &
//
// Tags nest. The parser is small on purpose: no attributes beyond the
// colour, no scripts, no links (a notice has an action button for that).

import type { CSSProperties, ReactNode } from "react";

type Node = string | { tag: string; arg?: string; children: Node[] };

const TAGS = new Set(["b", "i", "u", "s", "code", "small", "muted", "good", "warn", "bad", "info", "accent", "tag", "c", "br"]);
const TONES: Record<string, string> = {
  good: "var(--state-good)",
  warn: "var(--state-paused)",
  bad: "var(--state-dead)",
  info: "var(--state-checking)",
  accent: "var(--accent)",
  muted: "var(--muted)",
};

function unescape(s: string): string {
  return s.replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&amp;/g, "&");
}

/// Text that must come out as written, with no tag in it taking effect.
export function esc(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

export function parseMarkup(text: string): Node[] {
  const root: { tag: string; children: Node[] } = { tag: "root", children: [] };
  const stack: { tag: string; arg?: string; children: Node[] }[] = [root];
  const re = /<(\/?)([a-z]+)(?:=([^<>]*))?>/g;
  let last = 0;
  let m: RegExpExecArray | null;
  const top = () => stack[stack.length - 1]!;
  while ((m = re.exec(text))) {
    const [whole, close, name, arg] = m;
    if (!TAGS.has(name!)) continue;
    if (m.index > last) top().children.push(unescape(text.slice(last, m.index)));
    last = m.index + whole.length;
    if (name === "br") {
      top().children.push({ tag: "br", children: [] });
    } else if (close) {
      let i = stack.length - 1;
      while (i > 0 && stack[i]!.tag !== name) i--;
      if (i === 0) top().children.push(whole);
      else stack.length = i;
    } else {
      const node = { tag: name!, arg, children: [] as Node[] };
      top().children.push(node);
      stack.push(node);
    }
  }
  if (last < text.length) top().children.push(unescape(text.slice(last)));
  return root.children;
}

function colour(arg: string | undefined): string | undefined {
  if (!arg) return undefined;
  const a = arg.trim();
  if (/^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(a)) return a;
  return TONES[a];
}

function lines(s: string, key: string, out: ReactNode[]) {
  s.split("\n").forEach((p, i) => {
    if (i > 0) out.push(<br key={`${key}-${i}`} />);
    if (p) out.push(p);
  });
}

function render(nodes: Node[], prefix: string): ReactNode[] {
  const out: ReactNode[] = [];
  nodes.forEach((n, i) => {
    const key = `${prefix}${i}`;
    if (typeof n === "string") {
      lines(n, key, out);
      return;
    }
    const kids = render(n.children, key + ".");
    switch (n.tag) {
      case "br":
        out.push(<br key={key} />);
        break;
      case "b":
        out.push(<b key={key}>{kids}</b>);
        break;
      case "i":
        out.push(<i key={key}>{kids}</i>);
        break;
      case "u":
        out.push(<u key={key}>{kids}</u>);
        break;
      case "s":
        out.push(<s key={key}>{kids}</s>);
        break;
      case "code":
        out.push(
          <code key={key} className="rt-code">
            {kids}
          </code>,
        );
        break;
      case "c": {
        const c = colour(n.arg);
        const style: CSSProperties | undefined = c ? { color: c } : undefined;
        out.push(
          <span key={key} className="rt-c" style={style}>
            {kids}
          </span>,
        );
        break;
      }
      default:
        out.push(
          <span key={key} className={`rt-${n.tag}`}>
            {kids}
          </span>,
        );
    }
  });
  return out;
}

/// Plain text with the notice markup applied.
export default function RichText({ text, className }: { text: string; className?: string }) {
  return <span className={className}>{render(parseMarkup(text), "")}</span>;
}

/// The text alone, for titles in attributes and the window title.
export function plainText(text: string): string {
  const walk = (nodes: Node[]): string => nodes.map((n) => (typeof n === "string" ? n : n.tag === "br" ? "\n" : walk(n.children))).join("");
  return walk(parseMarkup(text));
}
