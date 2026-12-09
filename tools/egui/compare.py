"""Compare the egui styling kit with the web app's own controls.

Takes a picture of `hyrust-app`'s gallery and of tools/egui/gallery.html
(headless Chrome, same window size, 100% scale), and writes them side by
side with a difference picture into the folder given.

    cargo build -p hyrust-app
    python -B tools/egui/compare.py <out-dir> [--light] [--accent NAME] [--focus]
    python -B tools/egui/compare.py <out-dir> --booru THEME
    python -B tools/egui/compare.py <out-dir> --connect hyrust|booru

`--connect` compares a connection page's card: the app says where it drew
the card, tools/egui/connect.html puts the web's at the same place, and
only the card is compared (the app has things around it the web has not).

Prints how many pixels differ noticeably. Text never matches a browser's
exactly (it rasterises glyphs differently); outlines, sizes and positions
should.
"""
import pathlib
import subprocess
import sys

from PIL import Image, ImageChops

ROOT = pathlib.Path(__file__).resolve().parents[2]
CHROME = r"C:\Program Files\Google\Chrome\Application\chrome.exe"


def shoot(out, page):
    subprocess.run(
        [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
         "--window-size=1600,760", f"--user-data-dir={out / 'profile'}", "--allow-file-access-from-files", "--virtual-time-budget=3000",
         f"--screenshot={out / 'web.png'}", page],
        check=True, capture_output=True)


def report(out, a, b):
    w, h = a.size
    side = Image.new("RGB", (w, 2 * h))
    side.paste(a, (0, 0))
    side.paste(b, (0, h))
    side.save(out / "side.png")
    diff = ImageChops.difference(a, b).convert("L")
    diff.point(lambda v: min(255, v * 4)).save(out / "diff.png")
    bad = sum(1 for v in diff.tobytes() if v > 40)
    print(f"pixels differing by more than 40: {bad} of {w * h}")
    print(f"egui above, web below: {out / 'side.png'}")


def connect(out, args):
    view = args[args.index("--connect") + 1]
    rest = [a for a in args if a not in ("--connect", view)]
    app = ROOT / "target" / "debug" / "hyrust-app.exe"
    # its own empty settings folder, never the real one
    said = subprocess.run([str(app), "--view", view, "--data-dir", str(out / "data"), "--screenshot", str(out / "egui.png"), *rest],
                          check=True, capture_output=True, text=True).stdout
    x, y, w, h = (float(v) for v in next(line for line in said.splitlines() if line.startswith("card ")).split()[1:])
    query = [f"view={view}", f"x={x}", f"y={y}", f"w={w}"]
    if "--light" in rest:
        query.append("light")
    if "--theme" in rest:
        query.append("theme=" + rest[rest.index("--theme") + 1])
    shoot(out, (ROOT / "tools" / "egui" / "connect.html").as_uri() + "?" + "&".join(query))
    box = (round(x), round(y), round(x + w), round(y + h))
    print(f"the card: {box}")
    report(out, Image.open(out / "egui.png").convert("RGB").crop(box), Image.open(out / "web.png").convert("RGB").crop(box))


def main():
    args = sys.argv[1:]
    out = pathlib.Path(args.pop(0)).resolve()
    out.mkdir(parents=True, exist_ok=True)
    if "--connect" in args:
        return connect(out, args)
    query = []
    if "--light" in args:
        query.append("light")
    if "--accent" in args:
        query.append("accent=" + args[args.index("--accent") + 1])
    if "--focus" in args:
        query.append("focus")
    app = ROOT / "target" / "debug" / "hyrust-app.exe"
    subprocess.run([str(app), "--gallery", "--screenshot", str(out / "egui.png"), *args], check=True)
    name = "gallery.html"
    if "--booru" in args:
        name = "booru.html"
        query.append("theme=" + args[args.index("--booru") + 1])
    page = (ROOT / "tools" / "egui" / name).as_uri() + ("?" + "&".join(query) if query else "")
    shoot(out, page)
    box = (0, 0, 1600, 700)
    report(out, Image.open(out / "egui.png").convert("RGB").crop(box), Image.open(out / "web.png").convert("RGB").crop(box))


main()
