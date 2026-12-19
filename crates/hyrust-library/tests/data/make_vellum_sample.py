"""Make vellum-sample.db: an invented database in old Vellum's own schema
(its CREATE TABLEs, then the columns it added later with ALTER TABLE, as a
long-running Vellum has them), for the import's test. Nothing in it is
anyone's: the stories, tags and authors are made up here.

Run from this folder: python make_vellum_sample.py
"""

import json
import os
import sqlite3
import struct
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
DB = os.path.join(HERE, "vellum-sample.db")
AUTHORS = os.path.join(HERE, "authors")

SCHEMA = """
CREATE TABLE stories(
  id INTEGER PRIMARY KEY, site TEXT NOT NULL, source_url TEXT UNIQUE, source_id TEXT,
  title TEXT, author TEXT, author_url TEXT, description TEXT, score INTEGER DEFAULT 0,
  rating TEXT, word_count INTEGER DEFAULT 0, published_at TEXT, created_at TEXT,
  updated_at TEXT, settings TEXT DEFAULT '{}'
);
CREATE TABLE chapters(
  id INTEGER PRIMARY KEY,
  story_id INTEGER NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL, title TEXT, content TEXT
);
CREATE TABLE tags(id INTEGER PRIMARY KEY, name TEXT UNIQUE);
CREATE TABLE story_tags(
  story_id INTEGER NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
  tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  origin TEXT DEFAULT 'site', PRIMARY KEY(story_id, tag_id)
);
CREATE TABLE categories(id INTEGER PRIMARY KEY, name TEXT UNIQUE, created_at TEXT);
CREATE TABLE series(id INTEGER PRIMARY KEY, name TEXT, created_at TEXT);
CREATE TABLE authors(name TEXT PRIMARY KEY, site TEXT, avatar TEXT, updated_at TEXT);
CREATE TABLE story_categories(
  story_id INTEGER NOT NULL REFERENCES stories(id) ON DELETE CASCADE,
  category_id INTEGER NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
  PRIMARY KEY(story_id, category_id)
);
CREATE TABLE author_settings(author TEXT PRIMARY KEY, settings TEXT);
CREATE TABLE app_settings(key TEXT PRIMARY KEY, value TEXT);
ALTER TABLE stories ADD COLUMN favorite INTEGER DEFAULT 0;
ALTER TABLE stories ADD COLUMN read_flag INTEGER DEFAULT 0;
ALTER TABLE stories ADD COLUMN progress TEXT DEFAULT '';
ALTER TABLE stories ADD COLUMN series_id INTEGER;
ALTER TABLE stories ADD COLUMN series_index INTEGER DEFAULT 0;
ALTER TABLE authors ADD COLUMN avatar_url TEXT;
ALTER TABLE chapters ADD COLUMN ckey TEXT;
CREATE UNIQUE INDEX ux_chapter_key ON chapters(story_id, ckey);
"""


def png(w, h):
    """A plain grey PNG, w by h."""
    raw = b"".join(b"\x00" + b"\x80\x80\x80" * w for _ in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def main():
    if os.path.exists(DB):
        os.remove(DB)
    c = sqlite3.connect(DB)
    c.executescript(SCHEMA)
    reader = {"fontSize": 18, "fontFamily": "serif", "lineHeight": 1.8, "maxWidth": 68, "theme": "midnight", "justify": False}
    c.execute("INSERT INTO app_settings VALUES('reader', ?)", (json.dumps(reader),))
    c.execute("INSERT INTO categories VALUES(1, 'Keepers', '2026-01-01T00:00:00Z')")
    c.execute("INSERT INTO series VALUES(1, 'Invented Saga', '2026-01-01T00:00:00Z')")
    stories = [
        (1, "ao3", "https://archiveofourown.org/works/900001", "900001", "Invented One", "inventor", "", "A made-up summary.", 5, "General", 0, "2026-01-01", "2026-01-02T10:00:00Z", "2026-01-02T10:00:00Z", "{}", 0, 1, "", None, 0),
        (2, "sofurry", "https://www.sofurry.com/view/900002", "900002", "Invented Two", "inventor", "", "Another.", 9, "Clean", 0, "2026-01-03", "2026-01-04T10:00:00Z", "2026-01-05T10:00:00Z", json.dumps({"fontSize": 24}), 1, 0, json.dumps({"chapter": 1, "para": 3}), 1, 1),
        (3, "furaffinity", "https://www.furaffinity.net/view/900003/", "900003", "Invented Three", "second inventor", "", "", 1, "General", 0, "", "2026-01-06T10:00:00Z", None, "{}", 0, 0, "", None, 0),
    ]
    c.executemany(
        "INSERT INTO stories(id,site,source_url,source_id,title,author,author_url,description,score,rating,word_count,published_at,created_at,updated_at,settings,favorite,read_flag,progress,series_id,series_index) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        stories,
    )
    chapters = [
        (1, 1, 0, "", "<p>Only chapter here.</p>", "https://archiveofourown.org/works/900001"),
        # saved out of order: Vellum keeps its order in idx
        (2, 2, 1, "Part two", "<p onclick=\"x()\">Part two words.</p>", "k2"),
        (3, 2, 0, "Part one", "<p>Part one text.</p>", "k1"),
        (4, 3, 0, "", "<p>Third story.</p>", "https://www.furaffinity.net/view/900003/"),
    ]
    c.executemany("INSERT INTO chapters(id,story_id,idx,title,content,ckey) VALUES(?,?,?,?,?,?)", chapters)
    c.executemany("INSERT INTO tags VALUES(?,?)", [(1, '"made up"'), (2, "your own tag")])
    c.executemany("INSERT INTO story_tags VALUES(?,?,?)", [(2, 1, "site"), (2, 2, "user"), (1, 1, "site")])
    c.execute("INSERT INTO story_categories VALUES(2, 1)")
    c.execute("INSERT INTO authors(name,site,avatar,updated_at,avatar_url) VALUES('inventor','ao3','a1b2c3.webp','2026-01-01T00:00:00Z',NULL)")
    c.execute("INSERT INTO authors(name,site,avatar,updated_at,avatar_url) VALUES('second inventor','furaffinity',NULL,'2026-01-01T00:00:00Z','https://example.com/av.png')")
    c.execute("INSERT INTO author_settings VALUES('inventor', ?)", (json.dumps({"theme": "slate"}),))
    c.commit()
    c.close()
    os.makedirs(AUTHORS, exist_ok=True)
    with open(os.path.join(AUTHORS, "a1b2c3.webp"), "wb") as f:
        f.write(png(4, 4))


if __name__ == "__main__":
    main()
