"""Makes gamevault-sample.db: a made-up GameVault database for the Nexus
import test (crates/hyrust-library/src/nexus_import.rs). Its tables are
GameVault's own (server.py SCHEMA, its added columns, library_cleanup's
tag_aliases); every value is invented.

    python -I make_gamevault_sample.py   # writes beside this script
"""
import json, os, sqlite3, sys

here = os.path.dirname(os.path.abspath(sys.argv[0]))
path = os.path.join(here, "gamevault-sample.db")
if os.path.exists(path):
    os.remove(path)
db = sqlite3.connect(path)
db.executescript("""
CREATE TABLE games (
  id TEXT PRIMARY KEY, title TEXT NOT NULL, description TEXT NOT NULL DEFAULT '',
  authors TEXT NOT NULL DEFAULT '[]', thumbnail TEXT NOT NULL DEFAULT '', banner TEXT NOT NULL DEFAULT '',
  gallery TEXT NOT NULL DEFAULT '[]', rating REAL NOT NULL DEFAULT 0, favorite INTEGER NOT NULL DEFAULT 0,
  bad INTEGER NOT NULL DEFAULT 0, downloaded INTEGER NOT NULL DEFAULT 0, deletion_status TEXT NOT NULL DEFAULT 'none',
  source_urls TEXT NOT NULL DEFAULT '[]', download_urls TEXT NOT NULL DEFAULT '[]', external_ids TEXT NOT NULL DEFAULT '[]',
  format TEXT NOT NULL DEFAULT 'unknown', launch_target TEXT NOT NULL DEFAULT '', version TEXT NOT NULL DEFAULT '',
  installed_version TEXT NOT NULL DEFAULT '', origin TEXT NOT NULL DEFAULT 'manual', source TEXT NOT NULL DEFAULT '',
  rel_path TEXT NOT NULL DEFAULT '', previous_paths TEXT NOT NULL DEFAULT '[]', archive_only INTEGER NOT NULL DEFAULT 0,
  size_bytes INTEGER NOT NULL DEFAULT 0, manual_fields TEXT NOT NULL DEFAULT '[]', playtime_seconds INTEGER NOT NULL DEFAULT 0,
  last_played_at TEXT, missing INTEGER NOT NULL DEFAULT 0, needs_review INTEGER NOT NULL DEFAULT 0,
  review_reason TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL, updated_at TEXT NOT NULL
);
CREATE TABLE game_tags (game_id TEXT NOT NULL, tag TEXT NOT NULL, PRIMARY KEY (game_id, tag));
CREATE TABLE collections (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, created_at TEXT NOT NULL);
CREATE TABLE collection_members (collection_id TEXT NOT NULL, game_id TEXT NOT NULL, idx INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (collection_id, game_id));
CREATE TABLE tag_aliases (alias TEXT PRIMARY KEY, canonical TEXT NOT NULL, origin TEXT NOT NULL,
  confidence REAL NOT NULL DEFAULT 1, state TEXT NOT NULL DEFAULT 'accepted', reason TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
""")
# columns GameVault added later, as its migrations do: rows written
# before them have none of these values
db.execute("INSERT INTO games(id,title,created_at,updated_at) VALUES('g3','Third Game','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z')")
for column, ddl in (("category", "TEXT NOT NULL DEFAULT 'game'"),
                    ("completion_status", "TEXT NOT NULL DEFAULT 'not-started'"), ("walkthrough", "TEXT NOT NULL DEFAULT ''"),
                    ("launch_profiles", "TEXT NOT NULL DEFAULT '[]'"), ("description_format", "TEXT NOT NULL DEFAULT 'plain'"),
                    ("metadata_provenance", "TEXT NOT NULL DEFAULT '{}'")):
    db.execute(f"ALTER TABLE games ADD COLUMN {column} {ddl}")
db.execute("""INSERT INTO games(id,title,authors,thumbnail,gallery,rating,favorite,source_urls,download_urls,format,version,
  installed_version,rel_path,size_bytes,manual_fields,playtime_seconds,last_played_at,created_at,updated_at,completion_status,walkthrough)
  VALUES('g1','First Game',?,?,?,4,1,?,?,'renpy','0.5','0.4','Ren''Py/First Game',1000,?,3600,'2026-11-01T12:00:00Z',
  '2026-02-01T00:00:00Z','2026-11-01T12:00:00Z','in-progress','Take the left door.')""",
  (json.dumps(["Dev One"]), "/covers/g1/abc.png", json.dumps(["/covers/g1/missing.png"]),
   json.dumps(["https://f95zone.to/threads/first-game-v0-5-dev-one.12345/"]), json.dumps(["https://example.com/dl"]),
   json.dumps(["title", "source_urls"])))
db.execute("""INSERT INTO games(id,title,thumbnail,format,created_at,updated_at)
  VALUES('g2','Second Game','https://example.com/cover.jpg','unity','2026-03-01T00:00:00Z','2026-03-01T00:00:00Z')""")
for g, t in (("g1", "sci_fi"), ("g1", "Fantasy"), ("g2", "fantasy")):
    db.execute("INSERT INTO game_tags VALUES(?,?)", (g, t))
for a, c, state in (("sci_fi", "scifi", "accepted"), ("scifi", "science fiction", "accepted"), ("fantasy", "high fantasy", "proposed")):
    db.execute("INSERT INTO tag_aliases(alias,canonical,origin,state,created_at,updated_at) VALUES(?,?,'test',?,'x','x')", (a, c, state))
db.execute("INSERT INTO collections VALUES('c1','Favourite RPGs','x')")
db.execute("INSERT INTO collections VALUES('c2','Later','x')")
for c, g, i in (("c1", "g1", 1), ("c1", "g2", 0), ("c2", "g1", 0), ("c2", "g3", 0)):
    db.execute("INSERT INTO collection_members VALUES(?,?,?)", (c, g, i))
db.commit()
db.execute("VACUUM")
db.close()
print(path, os.path.getsize(path))
