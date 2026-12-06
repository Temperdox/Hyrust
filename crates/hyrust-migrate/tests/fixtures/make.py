#!/usr/bin/env python3
"""Build two tiny Hydrus-shaped databases for the migration tests.

v1 is a library of three files; v2 is the same library a day later: one
file trashed, one purged, one new, one retagged, inbox changed. Only the
tables and columns the migrator reads are created. Re-run to regenerate.
"""
import json
import os
import sqlite3

HERE = os.path.dirname(os.path.abspath(__file__))

# Hydrus service ids/types: 1 = my files (2), 2 = trash (14), 3 = my tags (5)
SERVICES = [(1, 2, "my files"), (2, 14, "trash"), (3, 5, "my tags")]

# hash_id -> 32-byte hash (deterministic)
def h(n):
    return bytes([n] * 32)

FILES = {
    1: dict(mime=2, size=1000, w=10, h=10),  # A png
    2: dict(mime=1, size=2000, w=20, h=20),  # B jpg
    3: dict(mime=2, size=3000, w=30, h=30),  # C png
    4: dict(mime=2, size=4000, w=40, h=40),  # N (only in v2)
}
# tag_id -> (namespace_id, subtag_id); namespace 1 = "", 2 = "species"
TAGS = {1: (2, 1), 2: (2, 2), 3: (1, 3), 4: (2, 4), 5: (1, 5)}  # species:cat, species:dog, fox, species:bird, animal
SUBTAGS = {1: "cat", 2: "dog", 3: "fox", 4: "bird", 5: "animal"}

T0 = 1_700_000_000_000

# Hydrus serialised objects. The downloader objects are Hydrus's stock e621
# ones (hyrust-downloader/fixtures/e621_hydrus_defaults.json, see
# hydrus_defaults.py), plus an e926 generator made from the e621 one: all are
# for sites Hyrust has built-in definitions for, so the migrator drops the url
# classes and parsers and keeps nothing of them. One url class is copied to a
# made-up site so that a kept class, its link and parser are exercised too.
DOWNLOADER_FIXTURE = os.path.join(HERE, "..", "..", "..", "hyrust-downloader", "fixtures", "e621_hydrus_defaults.json")
MY_TAGS_KEY = (bytes([3]) * 32).hex()
SUB_GUG_KEY = "c9" * 32  # the e926 tag search generator made below
# Each api url class with the parser Hydrus links it to (by the parsers'
# example urls; hyrust-downloader's tests check the same links).
LINKS = {
    "e621 file page api": "e621 file page api parser",
    "e621 gallery page api": "e621 gallery page api parser",
    "e621 pools page api": "e621 pool api parser",
}
FOREIGN_CLASS_KEY = "ab" * 32
CONTAINER_1 = "11" * 32
CONTAINER_2 = "22" * 32
CONTAINER_OLD = "33" * 32


def slist(items):
    """A Hydrus serialisable list of objects."""
    return [26, 3, [[2, o] for o in items]]


def domain_manager():
    d = json.load(open(DOWNLOADER_FIXTURE, encoding="utf-8"))
    classes = list(d["url_classes"])
    class_key = {c[1]: c[3][0] for c in classes}
    parser_key = {p[1]: p[3][1] for p in d["parsers"]}
    links = [[class_key[c], parser_key[p]] for c, p in LINKS.items()]
    # An e926 generator: the stock e621 one on its sister site.
    e621_gug = d["gugs"][0]
    e926_gug = json.loads(json.dumps(e621_gug).replace("e621.net", "e926.net").replace(e621_gug[3][0], SUB_GUG_KEY))
    e926_gug[1] = "e926 tag search"
    # A copy of the post api url class on a site without built-in definitions.
    original = next(c for c in classes if c[1] == "e621 file page api")
    original_key = original[3][0]
    foreign = json.loads(json.dumps(original).replace("e621.net", "example-booru.test").replace(original_key, FOREIGN_CLASS_KEY))
    foreign[1] = "example booru post"
    classes.append(foreign)
    links.append([FOREIGN_CLASS_KEY, parser_key[LINKS["e621 file page api"]]])
    return [
        slist(d["gugs"] + [e926_gug]),
        [26, 3, []],
        slist(classes),
        [26, 3, []],
        [33, 1, links],
        [26, 3, []],
        [26, 3, []],
        slist(d["parsers"]),
        [],
    ]


def tag_filter():
    return [44, 1, [[], [], False]]


def service_tag_import_options(get_tags, additional):
    return [65, 4, [get_tags, tag_filter(), additional, True, True, True, False, tag_filter(), False, False]]


def tag_import_options(entries):
    return [151, 1, [[key, service_tag_import_options(g, a)] for (key, g, a) in entries]]


def import_options_container():
    pairs = [
        [[0, 3], [2, [149, 1, [[103, 1, []], True, True, True, True, False]]]],  # locations: archive
        [[0, 1], [2, [148, 1, [False, True, [14, 1, []], None, None, None, None, None]]]],  # file filtering: deleted ok
        [[0, 4], [2, tag_import_options([(MY_TAGS_KEY, True, ["from hydrus"])])]],
    ]
    return [143, 1, [21, 2, pairs]]


def query_header(container, text, display, last, next_check, paused, checker_status, extra_tags, velocity):
    return [87, 3, [
        container, text, display, False, last, next_check, paused, checker_status, 0,
        [89, 1, [last, [[1, 2]], last]], 250, 100,
        tag_import_options([(MY_TAGS_KEY, False, extra_tags)] if extra_tags else []),
        velocity, "whatever", None, None,
    ]]


def file_seed(url, status, created, primary=()):
    return [57, 8, [1, url, url, created, created, None, status, "", None, {}, [], [77, 1, []], list(primary), [], [], [], []]]


def container(seeds):
    return [[67, 1, [26, 3, []]], [8, 8, slist(seeds)]]


def subscription(headers):
    return [
        [SUB_GUG_KEY, "e926 tag search"],
        headers,
        [52, 1, [4, 86400, 30 * 86400, [1, 90 * 86400]]],
        100, 50, False, False,
        import_options_container(),
        0, "", True, True, False, None, True,
    ]


def write_dumps(client):
    client.executescript(
        """
        CREATE TABLE json_dumps (dump_type INTEGER PRIMARY KEY, version INTEGER, dump BLOB_BYTES);
        CREATE TABLE json_dumps_named (dump_type INTEGER, dump_name TEXT, version INTEGER, timestamp_ms INTEGER, dump BLOB_BYTES, PRIMARY KEY (dump_type, dump_name, timestamp_ms));
        CREATE TABLE json_dumps_hashed (hash BLOB_BYTES PRIMARY KEY, dump_type INTEGER, version INTEGER, dump BLOB_BYTES);
        """
    )
    blob = lambda v: sqlite3.Binary(json.dumps(v).encode("utf-8"))
    client.execute("INSERT INTO json_dumps VALUES (53, 7, ?)", (blob(domain_manager()),))
    client.execute("INSERT INTO json_dumps VALUES (22, 8, ?)", (blob([1, 2, 3]),))
    # Query one: a long log so the dump spans overflow pages. The first 100
    # seeds carry a direct file url too; one seed was never tried and one
    # failed, neither counts as seen.
    seeds = [file_seed("https://e926.net/posts/%d" % i, 1, T0 // 1000 + i, ["https://static1.e926.net/data/%d.png" % i] if i < 100 else ()) for i in range(3000)]
    seeds.append(file_seed("https://e926.net/posts/9000", 0, T0 // 1000 + 9000))
    seeds.append(file_seed("https://e926.net/posts/9001", 4, T0 // 1000 + 9001))
    client.execute("INSERT INTO json_dumps_named VALUES (86, ?, 1, ?, ?)", (CONTAINER_1, T0, blob(container(seeds))))
    client.execute(
        "INSERT INTO json_dumps_named VALUES (86, ?, 1, ?, ?)",
        (CONTAINER_2, T0, blob(container([file_seed("https://e926.net/posts/1", 2, T0 // 1000), file_seed("https://e926.net/posts/2", 3, T0 // 1000)]))),
    )
    client.execute("INSERT INTO json_dumps_named VALUES (86, ?, 1, ?, ?)", (CONTAINER_OLD, T0, blob(container([file_seed("https://e926.net/posts/777777", 1, T0 // 1000)]))))
    last = T0 // 1000 + 10_000
    headers = [
        query_header(CONTAINER_1, "fox solo", None, last, last + 86400, False, 0, ["hyrust test"], [3, 86400]),
        query_header(CONTAINER_2, "wolf solo", "wolves", last, last + 86400, True, 1, [], [0, 90 * 86400]),
    ]
    # An older version of the same subscription: one query, a different log.
    old_headers = [query_header(CONTAINER_OLD, "fox", None, 0, 0, False, 0, [], [0, 1])]
    client.execute("INSERT INTO json_dumps_named VALUES (88, 'test sub', 4, ?, ?)", (T0 - 1000, blob(subscription(old_headers))))
    client.execute("INSERT INTO json_dumps_named VALUES (88, 'test sub', 4, ?, ?)", (T0, blob(subscription(headers))))
    client.execute("INSERT INTO json_dumps_named VALUES (97, 'tracker', 1, ?, ?)", (T0, blob([1])))


def build(path, version):
    for name in ("client.db", "client.master.db", "client.mappings.db"):
        p = os.path.join(path, name)
        if os.path.exists(p):
            os.remove(p)
    os.makedirs(path, exist_ok=True)
    master = sqlite3.connect(os.path.join(path, "client.master.db"))
    client = sqlite3.connect(os.path.join(path, "client.db"))
    mappings = sqlite3.connect(os.path.join(path, "client.mappings.db"))

    master.executescript(
        """
        CREATE TABLE hashes (hash_id INTEGER PRIMARY KEY, hash BLOB UNIQUE);
        CREATE TABLE local_hashes (hash_id INTEGER PRIMARY KEY, md5 BLOB, sha1 BLOB, sha512 BLOB);
        CREATE TABLE namespaces (namespace_id INTEGER PRIMARY KEY, namespace TEXT UNIQUE);
        CREATE TABLE subtags (subtag_id INTEGER PRIMARY KEY, subtag TEXT UNIQUE);
        CREATE TABLE tags (tag_id INTEGER PRIMARY KEY, namespace_id INTEGER, subtag_id INTEGER);
        CREATE TABLE urls (url_id INTEGER PRIMARY KEY, domain_id INTEGER, url TEXT UNIQUE);
        """
    )
    present = [1, 2, 3] if version == 1 else [1, 2, 3, 4]
    for hid in present:
        master.execute("INSERT INTO hashes VALUES (?, ?)", (hid, h(hid)))
    master.execute("INSERT INTO namespaces VALUES (1, '')")
    master.execute("INSERT INTO namespaces VALUES (2, 'species')")
    for sid, sub in SUBTAGS.items():
        master.execute("INSERT INTO subtags VALUES (?, ?)", (sid, sub))
    for tid, (ns, sub) in TAGS.items():
        master.execute("INSERT INTO tags VALUES (?, ?, ?)", (tid, ns, sub))
    master.commit()

    client.executescript(
        """
        CREATE TABLE services (service_id INTEGER PRIMARY KEY, service_key BLOB UNIQUE, service_type INTEGER, name TEXT, dictionary_string TEXT);
        CREATE TABLE files_info (hash_id INTEGER PRIMARY KEY, size INTEGER, mime INTEGER, width INTEGER, height INTEGER, duration INTEGER, num_frames INTEGER, has_audio INTEGER_BOOLEAN, num_words INTEGER);
        CREATE TABLE file_inbox (hash_id INTEGER PRIMARY KEY);
        CREATE TABLE file_modified_timestamps (hash_id INTEGER PRIMARY KEY, file_modified_timestamp_ms INTEGER);
        CREATE TABLE current_files_1 (hash_id INTEGER PRIMARY KEY, timestamp_ms INTEGER);
        CREATE TABLE deleted_files_1 (hash_id INTEGER PRIMARY KEY, timestamp_ms INTEGER, original_timestamp_ms INTEGER);
        CREATE TABLE current_files_2 (hash_id INTEGER PRIMARY KEY, timestamp_ms INTEGER);
        CREATE TABLE deleted_files_2 (hash_id INTEGER PRIMARY KEY, timestamp_ms INTEGER, original_timestamp_ms INTEGER);
        CREATE TABLE url_map (hash_id INTEGER, url_id INTEGER, PRIMARY KEY (hash_id, url_id));
        CREATE TABLE current_tag_siblings_3 (bad_tag_id INTEGER, good_tag_id INTEGER, PRIMARY KEY (bad_tag_id, good_tag_id));
        CREATE TABLE current_tag_parents_3 (child_tag_id INTEGER, parent_tag_id INTEGER, PRIMARY KEY (child_tag_id, parent_tag_id));
        CREATE TABLE tag_sibling_application (master_service_id INTEGER, service_index INTEGER, application_service_id INTEGER, PRIMARY KEY (master_service_id, service_index));
        CREATE TABLE tag_parent_application (master_service_id INTEGER, service_index INTEGER, application_service_id INTEGER, PRIMARY KEY (master_service_id, service_index));
        """
    )
    for sid, stype, name in SERVICES:
        client.execute("INSERT INTO services VALUES (?, ?, ?, ?, '')", (sid, bytes([sid]) * 32, stype, name))
    for hid in present:
        f = FILES[hid]
        client.execute(
            "INSERT INTO files_info VALUES (?, ?, ?, ?, ?, NULL, NULL, 0, NULL)",
            (hid, f["size"], f["mime"], f["w"], f["h"]),
        )
    if version == 1:
        my = [(1, T0 + 1000), (2, T0 + 2000), (3, T0 + 3000)]
        trash = []
        deleted_my = []
        deleted_trash = []
        inbox = [1]
    else:
        # B trashed, C purged, N new; A archived, N in inbox.
        my = [(1, T0 + 1000), (4, T0 + 90_000_000)]
        trash = [(2, T0 + 80_000_000)]
        deleted_my = [(2, T0 + 80_000_000, T0 + 2000), (3, T0 + 85_000_000, T0 + 3000)]
        deleted_trash = [(3, T0 + 86_000_000, T0 + 85_000_000)]
        inbox = [4]
    client.executemany("INSERT INTO current_files_1 VALUES (?, ?)", my)
    client.executemany("INSERT INTO current_files_2 VALUES (?, ?)", trash)
    client.executemany("INSERT INTO deleted_files_1 VALUES (?, ?, ?)", deleted_my)
    client.executemany("INSERT INTO deleted_files_2 VALUES (?, ?, ?)", deleted_trash)
    client.executemany("INSERT INTO file_inbox VALUES (?)", [(x,) for x in inbox])
    if version == 2:
        # v2's media was moved (database > move media files): files to a
        # folder beside the database, thumbnails elsewhere. Hydrus stores a
        # location inside the database folder relative to it.
        client.execute("CREATE TABLE client_files_subfolders (prefix TEXT, location TEXT, purge INTEGER_BOOLEAN, PRIMARY KEY (prefix, location))")
        rows = [(f"f{i:02x}", "media", 0) for i in range(256)] + [(f"t{i:02x}", "thumbs", 0) for i in range(256)]
        client.executemany("INSERT INTO client_files_subfolders VALUES (?, ?, ?)", rows)
    # species:dog is a sibling of species:cat; species:cat has the parent animal
    client.execute("INSERT INTO current_tag_siblings_3 VALUES (2, 1)")
    client.execute("INSERT INTO current_tag_parents_3 VALUES (1, 5)")
    client.execute("INSERT INTO tag_sibling_application VALUES (3, 0, 3)")
    client.execute("INSERT INTO tag_parent_application VALUES (3, 0, 3)")
    write_dumps(client)
    client.commit()

    mappings.executescript(
        """
        CREATE TABLE current_mappings_3 (tag_id INTEGER, hash_id INTEGER, PRIMARY KEY (tag_id, hash_id));
        CREATE TABLE deleted_mappings_3 (tag_id INTEGER, hash_id INTEGER, PRIMARY KEY (tag_id, hash_id));
        CREATE TABLE pending_mappings_3 (tag_id INTEGER, hash_id INTEGER, PRIMARY KEY (tag_id, hash_id));
        CREATE TABLE petitioned_mappings_3 (tag_id INTEGER, hash_id INTEGER, reason_id INTEGER, PRIMARY KEY (tag_id, hash_id));
        """
    )
    if version == 1:
        cur = [(1, 1), (1, 2), (2, 3)]  # A cat, B cat, C dog
        dele = []
    else:
        cur = [(3, 1), (1, 2), (2, 3), (4, 4)]  # A fox, B cat, C dog, N bird
        dele = [(1, 1)]  # A lost cat
    mappings.executemany("INSERT INTO current_mappings_3 VALUES (?, ?)", cur)
    mappings.executemany("INSERT INTO deleted_mappings_3 VALUES (?, ?)", dele)
    mappings.commit()
    for c in (master, client, mappings):
        c.execute("VACUUM")
        c.close()


if __name__ == "__main__":
    build(os.path.join(HERE, "v1"), 1)
    build(os.path.join(HERE, "v2"), 2)
    print("fixtures written")
