#!/usr/bin/env python3
"""Build e621_hydrus_defaults.json: Hydrus's stock e621 downloader objects.

The tests of the Hydrus importer (tests/e621.rs) and the migration fixtures
(hyrust-migrate/tests/fixtures/make.py) need real Hydrus-format objects: a
gallery url generator, url classes and page parsers. These are the ones
Hydrus itself shipped as defaults (Hydrus is under the WTFPL), as kept by
the community downloader repository, in Hydrus's shareable PNG form:

  github.com/CuddleBear92/Hydrus-Presets-and-Scripts
    Downloaders/0 v665 old Hydrus Defaults/{gugs,url_classes,parsers}

Run it to download and decode them again; it needs only the standard
library. A Hydrus PNG is a greyscale image whose bytes are: a 2-byte height
of a header strip to skip, then a 4-byte payload length and the payload,
which is zlib-compressed serialised JSON ([type, name, version, info]).
"""
import json
import os
import struct
import urllib.parse
import urllib.request
import zlib

BASE = "https://raw.githubusercontent.com/CuddleBear92/Hydrus-Presets-and-Scripts/master/"
FOLDER = "Downloaders/0 v665 old Hydrus Defaults/"
OBJECTS = {
    "gugs": ["e621 tag search"],
    "url_classes": [
        "e621 file page",
        "e621 file page api",
        "e621 gallery page",
        "e621 gallery page api",
        "e621 pools page",
        "e621 pools page api",
    ],
    "parsers": ["e621 file page api parser", "e621 gallery page api parser", "e621 pool api parser"],
}
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "e621_hydrus_defaults.json")


def png_bytes(png):
    """The image's bytes, one per pixel, unfiltered."""
    assert png[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    i, idat, ihdr = 8, b"", None
    while i < len(png):
        (n,) = struct.unpack(">I", png[i : i + 4])
        kind, data = png[i + 4 : i + 8], png[i + 8 : i + 8 + n]
        i += 12 + n
        if kind == b"IHDR":
            ihdr = struct.unpack(">IIBBBBB", data)
        elif kind == b"IDAT":
            idat += data
    width, height, depth, colour = ihdr[:4]
    assert depth == 8, "8-bit images only"
    channels = {0: 1, 2: 3, 4: 2, 6: 4}[colour]
    raw, stride = zlib.decompress(idat), width * channels
    out, prev, p = bytearray(), bytearray(stride), 0
    for _ in range(height):
        f, line = raw[p], bytearray(raw[p + 1 : p + 1 + stride])
        p += 1 + stride
        for x in range(stride):
            a = line[x - channels] if x >= channels else 0
            up = prev[x]
            c = prev[x - channels] if x >= channels else 0
            if f == 1:
                line[x] = (line[x] + a) & 255
            elif f == 2:
                line[x] = (line[x] + up) & 255
            elif f == 3:
                line[x] = (line[x] + ((a + up) >> 1)) & 255
            elif f == 4:
                pa, pb, pc = abs(up - c), abs(a - c), abs(a + up - 2 * c)
                line[x] = (line[x] + (a if pa <= pb and pa <= pc else up if pb <= pc else c)) & 255
        out += line
        prev = line
    return width, bytes(out[::channels])


def hydrus_object(png):
    width, data = png_bytes(png)
    (header_rows,) = struct.unpack("!H", data[:2])
    rest = data[width * header_rows :]
    (n,) = struct.unpack("!I", rest[:4])
    return json.loads(zlib.decompress(rest[4 : 4 + n]).decode("utf-8"))


def main():
    out = {
        "source": "Hydrus's stock e621 downloader (WTFPL), from the community downloader repository; see hydrus_defaults.py",
        "gugs": [],
        "url_classes": [],
        "parsers": [],
    }
    for kind, names in OBJECTS.items():
        for name in names:
            url = BASE + urllib.parse.quote(f"{FOLDER}{kind}/{name}.png")
            with urllib.request.urlopen(url, timeout=60) as r:
                obj = hydrus_object(r.read())
            assert obj[1] == name, (obj[1], name)
            out[kind].append(obj)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        json.dump(out, f, indent=1, ensure_ascii=False)
        f.write("\n")
    print("wrote", OUT, {k: len(v) for k, v in out.items() if isinstance(v, list)})


if __name__ == "__main__":
    main()
