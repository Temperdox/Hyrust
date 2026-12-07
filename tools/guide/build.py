"""Build the guide: docs/guide/index.html and docs/guide/img/ from content.py
and a folder of screenshots (made by harness.mjs).

    python tools/guide/build.py <shots-dir>
"""
import html, os, shutil, sys
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
from content import PARTS, FAQ  # noqa: E402

SHOTS = sys.argv[1]
OUT = os.path.join(ROOT, "docs", "guide")
IMG = os.path.join(OUT, "img")
os.makedirs(IMG, exist_ok=True)
COLORS = ["#ff3b4e", "#ff9f1a", "#1fbf75", "#2f8cff", "#a55eea", "#f368e0", "#00b8d4", "#b8860b"]
used = set()


def img(name, alt, eager=False):
    src = os.path.join(SHOTS, name + ".webp")
    if not os.path.exists(src):
        raise SystemExit(f"no screenshot called {name}")
    shutil.copyfile(src, os.path.join(IMG, name + ".webp"))
    used.add(name)
    w, h = Image.open(src).size
    plain = html.escape(strip(alt), quote=True)
    return f'<img src="img/{name}.webp" width="{w}" height="{h}" alt="{plain}" {"" if eager else "loading=lazy "}data-zoom>'


def strip(s):
    out, tag = [], False
    for ch in s:
        if ch == "<": tag = True
        elif ch == ">": tag = False
        elif not tag: out.append(ch)
    return html.unescape("".join(out))


def block(b, first):
    k = b[0]
    if k == "p": return f"<p>{b[1]}</p>"
    if k == "h": return f"<h4>{b[1]}</h4>"
    if k == "ul": return "<ul>" + "".join(f"<li>{x}</li>" for x in b[1]) + "</ul>"
    if k == "tip": return f'<aside class="tip">{b[1]}</aside>'
    if k == "keys": return '<dl class="keys">' + "".join(f"<div><dt><kbd>{html.escape(a)}</kbd></dt><dd>{c}</dd></div>" for a, c in b[1]) + "</dl>"
    if k == "table":
        return '<div class="tbl"><table><thead><tr>' + "".join(f"<th>{x}</th>" for x in b[1]) + "</tr></thead><tbody>" + "".join("<tr>" + "".join(f"<td>{c}</td>" for c in r) + "</tr>" for r in b[2]) + "</tbody></table></div>"
    if k == "figs":
        return '<div class="figs">' + "".join(f"<figure>{img(n, c)}<figcaption>{c}</figcaption></figure>" for n, c in b[1]) + "</div>"
    if k == "fig":
        _, name, cap, steps = b
        w = Image.open(os.path.join(SHOTS, name + ".webp")).size[0]
        ol = ""
        if steps:
            ol = '<ol class="steps">' + "".join(f'<li><span class="n" style="--c:{COLORS[i % len(COLORS)]}">{i + 1}</span><span>{s}</span></li>' for i, s in enumerate(steps)) + "</ol>"
        cls = "fig" + (" narrow" if w < 1000 else "") + (" has-steps" if steps else "")
        return f'<figure class="{cls}"><div class="shot">{img(name, cap, first)}</div><figcaption>{cap}</figcaption>{ol}</figure>'
    raise SystemExit(f"unknown block {k}")


toc, body, first = [], [], True
for part, sections in PARTS:
    toc.append(f'<div class="toc-part">{part}</div>')
    body.append(f'<div class="part"><span>{part}</span></div>')
    for sid, title, blocks in sections:
        toc.append(f'<a href="#{sid}">{title}</a>')
        inner = []
        for b in blocks:
            inner.append(block(b, first and b[0] == "fig"))
            if b[0] == "fig": first = False
        body.append(f'<section id="{sid}"><h2><a class="anchor" href="#{sid}" aria-label="link to this section">#</a>{title}</h2>' + "".join(inner) + "</section>")
toc.append('<div class="toc-part">Questions</div><a href="#faq">FAQ</a>')
faq = "".join(f"<details><summary>{q}</summary><div>{a}</div></details>" for q, a in FAQ)
body.append(f'<div class="part"><span>Questions</span></div><section id="faq"><h2><a class="anchor" href="#faq" aria-label="link to this section">#</a>Frequently asked questions</h2><p><button class="link" id="faq-all" type="button">open all</button></p><div class="faq">{faq}</div></section>')

page = open(os.path.join(HERE, "template.html"), encoding="utf-8").read()
page = page.replace("<!--TOC-->", "".join(toc)).replace("<!--BODY-->", "".join(body))
open(os.path.join(OUT, "index.html"), "w", encoding="utf-8", newline="\n").write(page)
open(os.path.join(ROOT, "docs", ".nojekyll"), "w").write("")
open(os.path.join(ROOT, "docs", "index.html"), "w", encoding="utf-8", newline="\n").write(
    '<!doctype html><meta charset="utf-8"><title>Hyrust</title><meta http-equiv="refresh" content="0; url=guide/"><link rel="canonical" href="guide/"><p><a href="guide/">The Hyrust guide</a></p>\n')

# pictures no longer referenced are named, not deleted
stale = sorted(f for f in os.listdir(IMG) if f[:-5] not in used)
unused = sorted(f[:-5] for f in os.listdir(SHOTS) if f.endswith(".webp") and f[:-5] not in used)
size = sum(os.path.getsize(os.path.join(IMG, f)) for f in os.listdir(IMG))
print(f"{len(used)} pictures, {size // 1024} kB; page {len(page) // 1024} kB")
if stale: print("in docs/guide/img but not used:", " ".join(stale))
if unused: print("screenshots not used:", " ".join(unused))
