//! Reads `tests/fixtures/sample.db`, built with the sqlite3 CLI (page size
//! 1024) and checked against these values with SQL at creation time.

use std::path::PathBuf;

use hyrust_sqlite::{Database, Value};

fn open() -> Database {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sample.db");
    Database::open(path).expect("fixture opens")
}

#[test]
fn schema_and_page_count() {
    let db = open();
    assert_eq!(db.page_size(), 1024);
    assert_eq!(db.page_count(), 578);
    let names: Vec<&str> = db.tables().iter().map(|t| t.name.as_str()).collect();
    for expected in [
        "hashes",
        "files_info",
        "current_mappings_9",
        "notes",
        "url_map",
        "local_ratings",
        "services",
    ] {
        assert!(names.contains(&expected), "missing {expected}");
    }
    assert!(db.table("current_mappings_9").unwrap().without_rowid);
    assert_eq!(db.table("hashes").unwrap().rowid_alias, Some(0));
}

#[test]
fn rowid_table_with_blobs() {
    let db = open();
    let t = db.table("hashes").unwrap();
    assert_eq!(db.count_rows(t).unwrap(), 3000);
    let mut first = None;
    let mut last = None;
    for row in db.scan(t) {
        let row = row.unwrap();
        let id = row.i64(0).unwrap().unwrap();
        let hash = row.bytes(1).unwrap().unwrap();
        assert_eq!(hash.len(), 32);
        if id == 1 {
            first = Some(hash.to_vec());
        }
        if id == 3000 {
            last = Some(hash.to_vec());
        }
    }
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02X}")).collect::<String>();
    assert_eq!(
        hex(&first.unwrap()),
        "004E85BD001DA915A0A9D15E3894C5A355357025A5A9BA3D17870525A6844B3A"
    );
    assert_eq!(
        hex(&last.unwrap()),
        "D430B1329E9D4A26EEE43AD81B86FBF03913748A14B804D2EF9CEE4E68ECA313"
    );
}

#[test]
fn files_info_sums_including_nulls_and_small_ints() {
    let db = open();
    let t = db.table("files_info").unwrap();
    let (size, width, duration, has_audio, num_frames, mime) = (
        t.column("size").unwrap(),
        t.column("width").unwrap(),
        t.column("duration").unwrap(),
        t.column("has_audio").unwrap(),
        t.column("num_frames").unwrap(),
        t.column("mime").unwrap(),
    );
    let (mut s, mut w, mut d, mut a, mut nulls, mut frames) =
        (0i64, 0i64, 0i64, 0i64, 0usize, 0i64);
    let mut mime_zero = 0;
    for row in db.scan(t) {
        let row = row.unwrap();
        s += row.i64(size).unwrap().unwrap();
        w += row.i64(width).unwrap().unwrap();
        match row.i64(duration).unwrap() {
            Some(v) => d += v,
            None => nulls += 1,
        }
        a += row.i64(has_audio).unwrap().unwrap();
        frames += row.i64(num_frames).unwrap().unwrap();
        if row.i64(mime).unwrap() == Some(0) {
            mime_zero += 1;
        }
        assert!(row.get(t.column("num_words").unwrap()).unwrap().is_null());
    }
    assert_eq!(s, 4_501_500_000);
    assert_eq!(w, 4_801_500);
    assert_eq!(d, 2_140_000);
    assert_eq!(a, 428);
    assert_eq!(nulls, 3000 - 428);
    assert_eq!(frames, 428 * 120 + (3000 - 428));
    assert_eq!(mime_zero, 3000 / 90);
}

#[test]
fn without_rowid_table_spanning_interior_pages() {
    let db = open();
    let t = db.table("current_mappings_9").unwrap();
    let (mut n, mut tags, mut hashes) = (0u64, 0i64, 0i64);
    for row in db.scan(t) {
        let row = row.unwrap();
        n += 1;
        tags += row.i64(0).unwrap().unwrap();
        hashes += row.i64(1).unwrap().unwrap();
    }
    assert_eq!(n, 20000);
    assert_eq!(tags, 5_010_000);
    assert_eq!(hashes, 200_010_000);

    let p = db.table("petitioned_mappings_9").unwrap();
    let rows: Vec<(i64, i64, i64)> = db
        .scan(p)
        .map(|r| {
            let r = r.unwrap();
            (
                r.i64(0).unwrap().unwrap(),
                r.i64(1).unwrap().unwrap(),
                r.i64(2).unwrap().unwrap(),
            )
        })
        .collect();
    assert_eq!(rows, vec![(1, 2, 3), (4, 5, 6)]);
}

#[test]
fn overflow_text_and_unicode() {
    let db = open();
    let t = db.table("notes").unwrap();
    let mut by_id = std::collections::BTreeMap::new();
    for row in db.scan(t) {
        let row = row.unwrap();
        by_id.insert(row.i64(0).unwrap().unwrap(), row.text(1).unwrap().unwrap());
    }
    assert_eq!(by_id[&1], "short");
    assert_eq!(by_id[&2], "");
    assert_eq!(by_id[&3], "unicode ✓ ünïcödé");
    assert_eq!(by_id[&4].len(), 12800, "overflow payload reassembled");
    assert!(by_id[&4].bytes().all(|b| b.is_ascii_hexdigit()));
}

#[test]
fn composite_pk_rowid_table_floats_and_nulls() {
    let db = open();
    let t = db.table("url_map").unwrap();
    let rows: Vec<(i64, i64)> = db
        .scan(t)
        .map(|r| {
            let r = r.unwrap();
            (r.i64(0).unwrap().unwrap(), r.i64(1).unwrap().unwrap())
        })
        .collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.contains(&(1, 11)));

    let r = db.table("local_ratings").unwrap();
    let mut ratings: Vec<(i64, i64, Option<f64>)> = db
        .scan(r)
        .map(|row| {
            let row = row.unwrap();
            (
                row.i64(0).unwrap().unwrap(),
                row.i64(1).unwrap().unwrap(),
                row.f64(2).unwrap(),
            )
        })
        .collect();
    ratings.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        ratings,
        vec![(3, 1, Some(0.6)), (3, 2, Some(1.0)), (4, 1, None)]
    );
}

#[test]
fn services_with_autoincrement_alias() {
    let db = open();
    let t = db.table("services").unwrap();
    let mut seen = Vec::new();
    for row in db.scan(t) {
        let row = row.unwrap();
        let id = row.i64(0).unwrap().unwrap();
        let key = row.bytes(1).unwrap().unwrap();
        let kind = row.i64(2).unwrap().unwrap();
        assert_eq!(key.len(), 32);
        match row.get(4).unwrap() {
            Value::Text(_) | Value::Null => {}
            other => panic!("unexpected {other:?}"),
        }
        seen.push((id, kind));
    }
    assert_eq!(seen, vec![(1, 2), (2, 14), (3, 5)]);
}
