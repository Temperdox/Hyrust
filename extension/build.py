"""Package the companion for each browser.

    python extension/build.py

writes into extension/dist/:
  chromium/                              unpacked, for Brave, Opera GX, Chrome, Edge ("load unpacked")
  firefox/                               unpacked, for about:debugging
  hyrust-companion-<v>-chromium.zip      the same as a zip
  hyrust-companion-<v>-firefox.zip       what addons.mozilla.org takes for signing

The sources are the same for all; only the manifest differs. Chromium
runs the background as a service worker. Firefox runs it as a background
page and needs an add-on id and a statement of what data is sent.
"""

import json
import shutil
import sys
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
FILES = ["background.js", "core.js", "popup.html", "popup.js", "vellum.js", "vellum.css", "icon.png"]
GECKO_ID = "hyrust-companion@hyrust.invalid"


def manifest(target: str) -> dict:
    m = json.loads((HERE / "manifest.json").read_text(encoding="utf-8"))
    if target == "firefox":
        m["background"] = {"scripts": ["core.js", "background.js"]}
        # Vellum's FurAffinity capture: a copy of the page's own loads of
        # its pictures and story files, which the site refuses to a fetch
        # (Firefox only: Chromium has no filterResponseData)
        m["permissions"] = m["permissions"] + ["webRequest", "webRequestBlocking", "webRequestFilterResponse"]
        m["browser_specific_settings"] = {
            "gecko": {
                "id": GECKO_ID,
                # optional_host_permissions arrived in 128
                "strict_min_version": "128.0",
                # login cookies, and the pages and images sent by right-click, go to the address the user enters
                "data_collection_permissions": {"required": ["authenticationInfo", "websiteContent"]},
            }
        }
    return m


def build(target: str, dist: Path) -> Path:
    # written over in place: a browser may have this folder loaded
    out = dist / target
    out.mkdir(parents=True, exist_ok=True)
    for f in FILES:
        shutil.copyfile(HERE / f, out / f)
    m = manifest(target)
    (out / "manifest.json").write_text(json.dumps(m, indent=2) + "\n", encoding="utf-8")
    z = dist / f"hyrust-companion-{m['version']}-{target}.zip"
    with zipfile.ZipFile(z, "w", zipfile.ZIP_DEFLATED) as zf:
        for p in sorted(out.iterdir()):
            zf.write(p, p.name)
    return z


def main() -> int:
    dist = HERE / "dist"
    for target in ("chromium", "firefox"):
        print(build(target, dist).relative_to(HERE.parent))
    return 0


if __name__ == "__main__":
    sys.exit(main())
