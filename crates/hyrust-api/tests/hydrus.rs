//! The Hydrus-compatible Client API, driven the way Hydrus Companion,
//! Hydrus Web and the usual scripts drive Hydrus itself.
use std::io::Cursor;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use hyrust_api::hydrus::{HydrusState, router};
use hyrust_api::{ApiConfig, AppState};
use hyrust_core::Permission;
use hyrust_library::{ImportOptions, Library};
use serde_json::{Value, json};
use tower::ServiceExt;

fn png(w: u32, h: u32, seed: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x as u8).wrapping_mul(seed), y as u8, seed]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

struct Fixture {
    _dir: tempfile::TempDir,
    state: Arc<AppState>,
    key: String,
    search_key: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::init(dir.path()).unwrap();
    let opts = ImportOptions {
        tags: vec!["species:cat".parse().unwrap(), "red".parse().unwrap()],
        ..Default::default()
    };
    lib.import_bytes(png(300, 200, 3), None, &opts).unwrap();
    lib.import_bytes(png(640, 480, 7), None, &ImportOptions::default()).unwrap();
    let key = lib.create_access_key("everything", &Permission::ALL, hyrust_core::Role::Admin).unwrap();
    let search_key = lib.create_access_key("search only", &[Permission::SearchForAndFetchFiles], hyrust_core::Role::Admin).unwrap();
    let library = Arc::new(lib);
    let fetcher = Arc::new(
        hyrust_net::Fetcher::new(hyrust_net::NetConfig { per_domain_min_delay_ms: 0, retries: 0, ..Default::default() }).unwrap(),
    );
    let jobs = hyrust_jobs::Runner::new(Arc::clone(&library), fetcher, 1);
    Fixture {
        _dir: dir,
        state: Arc::new(AppState { nexus: hyrust_api::nexus_for(&library, &jobs), library, config: ApiConfig { no_auth: false, ..Default::default() }, jobs, hydrus: HydrusState::new(), metrics: Default::default(), setup: Default::default(), backup: Default::default(), guard: Default::default() }),
        key,
        search_key,
    }
}

/// A GET with Hydrus's percent-encoded JSON parameters.
fn q(pairs: &[(&str, Value)]) -> String {
    let parts: Vec<String> = pairs
        .iter()
        .map(|(k, v)| {
            let text = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            format!("{k}={}", url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>())
        })
        .collect();
    parts.join("&")
}

async fn call(fx: &Fixture, method: &str, path: &str, key: Option<&str>, body: Option<Value>) -> (StatusCode, Value, Vec<u8>, axum::http::HeaderMap) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(k) = key {
        req = req.header("Hydrus-Client-API-Access-Key", k);
    }
    let req = match body {
        Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json, bytes, headers)
}

#[tokio::test]
async fn versions_keys_and_sessions_follow_hydrus() {
    let fx = fixture();
    let (s, v, _, h) = call(&fx, "GET", "/api_version", None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["version"], json!(hyrust_api::hydrus::CLIENT_API_VERSION));
    assert_eq!(v["hydrus_version"], json!(hyrust_api::hydrus::HYDRUS_VERSION));
    assert!(h.get("hydrus-server").unwrap().to_str().unwrap().starts_with("client api/"));

    let (s, v, _, _) = call(&fx, "GET", "/verify_access_key", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    let (s, v, _, _) = call(&fx, "GET", "/verify_access_key", Some("00".repeat(32).as_str()), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let (s, v, _, _) = call(&fx, "GET", "/verify_access_key", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "everything");
    assert_eq!(v["permits_everything"], true);
    assert_eq!(v["basic_permissions"].as_array().unwrap().len(), 14);
    let (_, v, _, _) = call(&fx, "GET", "/verify_access_key", Some(&fx.search_key), None).await;
    assert_eq!(v["permits_everything"], false);
    assert_eq!(v["basic_permissions"], json!([3]));

    // A session key stands in for the access key; a bad one is 419.
    let (s, v, _, _) = call(&fx, "GET", "/session_key", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    let session = v["session_key"].as_str().unwrap().to_string();
    assert_eq!(session.len(), 64);
    let req = Request::builder()
        .uri("/verify_access_key")
        .header("Hydrus-Client-API-Session-Key", &session)
        .body(Body::empty())
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let req = Request::builder().uri("/verify_access_key").header("Hydrus-Client-API-Session-Key", "ab".repeat(32)).body(Body::empty()).unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status().as_u16(), 419);

    // The key may also ride in the query string, as Hydrus allows.
    let (s, _, _, _) = call(&fx, "GET", &format!("/verify_access_key?Hydrus-Client-API-Access-Key={}", fx.key), None, None).await;
    assert_eq!(s, StatusCode::OK);

    let (s, v, _, _) = call(&fx, "GET", "/nope", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(v["exception_type"], "NotFoundException");
    let (s, _, _, _) = call(&fx, "GET", "/client_info", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn import_time_predicates_in_hydrus_wording() {
    let fx = fixture();
    let count = |tags: serde_json::Value| {
        let fx = &fx;
        async move {
            let (s, v, _, _) = call(fx, "GET", &format!("/get_files/search_files?{}", q(&[("tags", tags)])), Some(&fx.key), None).await;
            assert_eq!(s, StatusCode::OK, "{v}");
            v["file_ids"].as_array().unwrap().len()
        }
    };
    let all = count(json!(["system:everything"])).await;
    assert!(all > 0);
    assert_eq!(count(json!(["system:import time: since 2020-01-01"])).await, all);
    assert_eq!(count(json!(["system:import time: before 2020-01-01"])).await, 0);
    assert_eq!(count(json!(["system:import time: since 7 days ago"])).await, all);
    assert_eq!(count(json!(["system:import time: before 7 days ago"])).await, 0);
    assert_eq!(count(json!(["system:import time < 7 days"])).await, all);
}

#[tokio::test]
async fn services_carry_hydrus_keys_and_types() {
    let fx = fixture();
    let (s, v, _, _) = call(&fx, "GET", "/get_services", Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // keyed by service key, as Hydrus returns it
    let services: Vec<serde_json::Value> = v["services"].as_object().unwrap().values().cloned().collect();
    for (k, s) in v["services"].as_object().unwrap() {
        assert_eq!(s["service_key"], json!(k));
    }
    let find = |t: u64| services.iter().find(|x| x["type"] == json!(t)).cloned().unwrap_or_else(|| panic!("no service of type {t} in {services:?}"));
    assert_eq!(find(10)["service_key"], "616c6c206b6e6f776e2074616773");
    assert_eq!(find(11)["service_key"], "616c6c206b6e6f776e2066696c6573");
    assert_eq!(find(15)["service_key"], "616c6c206c6f63616c2066696c6573");
    assert_eq!(find(21)["service_key"], "616c6c206c6f63616c206d65646961");
    assert_eq!(find(2)["type_pretty"], "local file domain");
    assert_eq!(find(5)["type_pretty"], "local tag domain");
    assert_eq!(find(14)["name"], "trash");
    assert!(!v["local_tags"].as_array().unwrap().is_empty());
    let key = find(5)["service_key"].as_str().unwrap().to_string();
    let (s, v, _, _) = call(&fx, "GET", &format!("/get_service?service_key={key}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["service"]["type"], 5);
    let (s, v, _, _) = call(&fx, "GET", "/get_service?service_name=all%20known%20tags", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["service"]["type"], 10);
}

#[tokio::test]
async fn search_metadata_file_and_thumbnail() {
    let fx = fixture();
    let (s, v, _, _) = call(&fx, "GET", &format!("/get_files/search_files?{}", q(&[("tags", json!(["species:cat"]))])), Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ids = v["file_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1);
    let cat = ids[0].as_u64().unwrap();

    // Everything, with an OR group and a limit, newest first by default.
    let path = format!("/get_files/search_files?{}", q(&[("tags", json!(["system:everything", ["red", "blue"], "system:limit = 1"])), ("return_hashes", json!(true))]));
    let (s, v, _, _) = call(&fx, "GET", &path, Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["file_ids"], json!([cat]));
    assert_eq!(v["hashes"].as_array().unwrap()[0].as_str().unwrap().len(), 64);
    let path = format!("/get_files/search_files?{}", q(&[("tags", json!(["system:everything"])), ("file_sort_type", json!(5)), ("file_sort_asc", json!(false))]));
    let (_, v, _, _) = call(&fx, "GET", &path, Some(&fx.search_key), None).await;
    assert_eq!(v["file_ids"].as_array().unwrap().len(), 2);
    assert_ne!(v["file_ids"][0], json!(cat), "widest first");
    let path = format!("/get_files/search_files?{}", q(&[("tags", json!(["system:width > 500 pixels", "system:filetype = image/png"]))]));
    let (_, v, _, _) = call(&fx, "GET", &path, Some(&fx.search_key), None).await;
    assert_eq!(v["file_ids"].as_array().unwrap().len(), 1);
    let path = format!("/get_files/search_files?{}", q(&[("tags", json!(["system:num pixels > 5"]))]));
    let (s, v, _, _) = call(&fx, "GET", &path, Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");

    let (s, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?{}", q(&[("file_ids", json!([cat]))])), Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["services"].is_object(), "keyed by service key, as Hydrus does");
    let m = &v["metadata"][0];
    assert_eq!(m["file_id"], json!(cat));
    assert_eq!(m["mime"], "image/png");
    assert_eq!(m["filetype_enum"], 2);
    assert_eq!(m["ext"], ".png");
    assert_eq!((m["width"].as_u64(), m["height"].as_u64()), (Some(300), Some(200)));
    assert_eq!((m["thumbnail_width"].as_u64(), m["thumbnail_height"].as_u64()), (Some(200), Some(133)));
    assert_eq!(m["is_inbox"], true);
    assert_eq!(m["is_local"], true);
    assert_eq!(m["is_trashed"], false);
    assert!(m["file_services"]["current"]["616c6c206c6f63616c206d65646961"]["time_imported"].is_u64());
    let all_tags = &m["tags"]["616c6c206b6e6f776e2074616773"]["display_tags"]["0"];
    assert_eq!(all_tags, &json!(["red", "species:cat"]));
    assert!(m["file_viewing_statistics"].is_array());
    assert!(m.get("notes").is_none());

    let hash = m["hash"].as_str().unwrap().to_string();
    let (s, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?{}", q(&[("hashes", json!([hash, "ff".repeat(32)])), ("only_return_identifiers", json!(true))])), Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["metadata"][0]["file_id"], json!(cat));
    assert!(v["metadata"][1]["file_id"].is_null());
    let (s, v, _, _) = call(&fx, "GET", "/get_files/file_metadata?file_id=999", Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");

    let (s, _, bytes, h) = call(&fx, "GET", &format!("/get_files/file?file_id={cat}"), Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h.get(header::CONTENT_TYPE).unwrap(), "image/png");
    assert!(h.get(header::CONTENT_DISPOSITION).unwrap().to_str().unwrap().starts_with("inline"));
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    let (s, _, bytes, _) = call(&fx, "GET", &format!("/get_files/thumbnail?hash={hash}"), Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(!bytes.is_empty());
    // Paths need the extra permission.
    let (s, _, _, _) = call(&fx, "GET", &format!("/get_files/file_path?file_id={cat}"), Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v, _, _) = call(&fx, "GET", &format!("/get_files/file_path?file_id={cat}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["path"].as_str().unwrap().ends_with(".png"));
}

#[tokio::test]
async fn tags_notes_urls_and_file_state_edits() {
    let fx = fixture();
    let (_, v, _, _) = call(&fx, "GET", "/get_services", Some(&fx.key), None).await;
    let tag_key = v["services"].as_object().unwrap().values().find(|x| x["type"] == 5).unwrap()["service_key"].as_str().unwrap().to_string();
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/search_files?{}", q(&[("tags", json!(["species:cat"]))])), Some(&fx.key), None).await;
    let cat = v["file_ids"][0].as_u64().unwrap();

    let (s, _, _, _) = call(&fx, "POST", "/add_tags/add_tags", Some(&fx.key), Some(json!({ "file_ids": [cat], "service_keys_to_tags": { tag_key.clone(): ["Blue Eyes", "series:test"] } }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _, _) = call(&fx, "POST", "/add_tags/add_tags", Some(&fx.key), Some(json!({ "file_ids": [cat], "service_keys_to_actions_to_tags": { tag_key.clone(): { "1": ["red"], "4": [["species:cat", "wrong"]] } } }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _, _) = call(&fx, "POST", "/add_tags/add_tags", Some(&fx.search_key), Some(json!({ "file_ids": [cat], "service_keys_to_tags": { tag_key.clone(): ["x"] } }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_ids=%5B{cat}%5D"), Some(&fx.key), None).await;
    assert_eq!(v["metadata"][0]["tags"][&tag_key]["storage_tags"]["0"], json!(["blue eyes", "series:test"]));

    let (s, v, _, _) = call(&fx, "GET", &format!("/add_tags/search_tags?{}", q(&[("search", json!("ser*"))])), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["tags"][0]["value"], "series:test");
    assert_eq!(v["tags"][0]["count"], 1);
    let (_, v, _, _) = call(&fx, "GET", &format!("/add_tags/clean_tags?{}", q(&[("tags", json!([" Big  Dog ", "series:Test"]))])), Some(&fx.key), None).await;
    assert_eq!(v["tags"], json!(["big dog", "series:test"]));

    let (s, v, _, _) = call(&fx, "POST", "/add_notes/set_notes", Some(&fx.key), Some(json!({ "file_id": cat, "notes": { "source": "a booru", "misc": "hello" } }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["notes"]["misc"], "hello");
    let (s, v, _, _) = call(&fx, "POST", "/add_notes/set_notes", Some(&fx.key), Some(json!({ "file_id": cat, "notes": { "misc": "other" }, "merge_cleverly": true }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["notes"]["misc (1)"], "other", "conflicts rename by default");
    let (s, _, _, _) = call(&fx, "POST", "/add_notes/delete_notes", Some(&fx.key), Some(json!({ "file_id": cat, "note_names": ["source"] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}&include_notes=true"), Some(&fx.key), None).await;
    assert_eq!(v["metadata"][0]["notes"], json!({ "misc": "hello", "misc (1)": "other" }));

    let (s, _, _, _) = call(&fx, "POST", "/add_urls/associate_url", Some(&fx.key), Some(json!({ "file_id": cat, "urls_to_add": ["https://example.org/post/1", "https://example.org/post/2"], "url_to_delete": "https://example.org/post/2" }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}"), Some(&fx.key), None).await;
    assert_eq!(v["metadata"][0]["known_urls"], json!(["https://example.org/post/1"]));
    let (s, v, _, _) = call(&fx, "GET", &format!("/add_urls/get_url_files?{}", q(&[("url", json!("https://example.org/post/1"))])), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["url_file_statuses"][0]["status"], 2);
    let (s, v, _, _) = call(&fx, "GET", &format!("/add_urls/get_url_info?{}", q(&[("url", json!("https://example.org/post/1"))])), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["url_type"], 5);

    let (s, _, _, _) = call(&fx, "POST", "/add_files/archive_files", Some(&fx.key), Some(json!({ "file_ids": [cat] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}"), Some(&fx.key), None).await;
    assert_eq!(v["metadata"][0]["is_inbox"], false);
    let (s, _, _, _) = call(&fx, "POST", "/add_files/delete_files", Some(&fx.key), Some(json!({ "file_ids": [cat], "reason": "test" }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}"), Some(&fx.key), None).await;
    assert_eq!(v["metadata"][0]["is_trashed"], true);
    assert_eq!(v["metadata"][0]["is_local"], true);
    let (s, _, _, _) = call(&fx, "POST", "/add_files/undelete_files", Some(&fx.key), Some(json!({ "file_ids": [cat] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}"), Some(&fx.key), None).await;
    assert_eq!(v["metadata"][0]["is_trashed"], false);
}

#[tokio::test]
async fn add_file_bytes_reports_hydrus_statuses() {
    let fx = fixture();
    let bytes = png(50, 40, 9);
    let req = Request::builder()
        .method("POST")
        .uri("/add_files/add_file")
        .header("Hydrus-Client-API-Access-Key", &fx.key)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes.clone()))
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(v["status"], 1, "{v}");
    assert_eq!(v["hash"].as_str().unwrap().len(), 64);
    let req = Request::builder()
        .method("POST")
        .uri("/add_files/add_file")
        .header("Hydrus-Client-API-Access-Key", &fx.key)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    let v: Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(v["status"], 2, "already in db");
    // A path the daemon cannot read is a failed import, reported, not an error.
    let (s, v, _, _) = call(&fx, "POST", "/add_files/add_file", Some(&fx.key), Some(json!({ "path": "C:/definitely/not/here.png" }))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["status"], 4, "{v}");
    assert!(v["note"].as_str().unwrap().contains("here.png"), "{v}");
}

#[tokio::test]
async fn cookies_headers_and_pages() {
    let fx = fixture();
    let (s, _, _, _) = call(&fx, "POST", "/manage_cookies/set_cookies", Some(&fx.key), Some(json!({ "cookies": [["sid", "abc", ".example.org", "/", 1900000000], ["old", "x", "example.org", "/", null]] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v, _, _) = call(&fx, "GET", "/manage_cookies/get_cookies?domain=sub.example.org", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let rows = v["cookies"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows.iter().find(|r| r[0] == "sid").unwrap()[4], 1900000000);
    let (s, _, _, _) = call(&fx, "POST", "/manage_cookies/set_cookies", Some(&fx.key), Some(json!({ "cookies": [["old", null, "example.org", "/", null]] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", "/manage_cookies/get_cookies?domain=example.org", Some(&fx.key), None).await;
    assert_eq!(v["cookies"].as_array().unwrap().len(), 1);
    let (s, _, _, _) = call(&fx, "GET", "/manage_cookies/get_cookies?domain=example.org", Some(&fx.search_key), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (s, _, _, _) = call(&fx, "POST", "/manage_headers/set_headers", Some(&fx.key), Some(json!({ "domain": "example.org", "headers": { "DNT": { "value": "1" } } }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", "/manage_headers/get_headers?domain=example.org", Some(&fx.key), None).await;
    assert_eq!(v["headers"]["DNT"]["value"], "1");
    assert_eq!(v["network_context"]["type"], 2);
    let (_, v, _, _) = call(&fx, "GET", "/manage_headers/get_headers", Some(&fx.key), None).await;
    assert!(v["headers"]["User-Agent"]["value"].as_str().unwrap().contains("Hyrust"));

    // A url added with a destination page name makes a page showing the job.
    let (s, v, _, _) = call(&fx, "POST", "/add_urls/add_url", Some(&fx.key), Some(json!({ "url": "https://example.org/post/9", "destination_page_name": "from companion" }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["human_result_text"].as_str().unwrap().contains("added successfully"));
    let (s, v, _, _) = call(&fx, "GET", "/manage_pages/get_pages", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let pages = v["pages"]["pages"].as_array().unwrap();
    let page = pages.iter().find(|p| p["name"] == "from companion").expect("page made");
    assert_eq!(page["page_type"], 6);
    assert_eq!(page["is_media_page"], true);
    let key = page["page_key"].as_str().unwrap();
    let (s, v, _, _) = call(&fx, "GET", &format!("/manage_pages/get_page_info?page_key={key}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["page_info"]["name"], "from companion");
    assert!(v["media"]["hash_ids"].is_array());
    let (s, _, _, _) = call(&fx, "POST", "/manage_pages/focus_page", Some(&fx.key), Some(json!({ "page_key": key }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _, _) = call(&fx, "POST", "/manage_pages/close_page", Some(&fx.key), Some(json!({ "page_key": key }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _, _) = call(&fx, "GET", &format!("/manage_pages/get_page_info?page_key={key}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, v, _, _) = call(&fx, "GET", "/manage_database/mr_bones", Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["boned_stats"]["num_inbox"], 2);
}

#[tokio::test]
async fn siblings_show_in_display_tags_and_relations() {
    let fx = fixture();
    fx.state
        .library
        .set_tag_rules(
            fx.state.library.default_tag_service().unwrap().id,
            &hyrust_api_types::TagRulesBody {
                siblings: vec![["species:cat".into(), "species:feline".into()]],
                parents: vec![["species:feline".into(), "animal".into()]],
                sources: vec![],
            },
        )
        .unwrap();
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/search_files?{}", q(&[("tags", json!(["animal"]))])), Some(&fx.key), None).await;
    let cat = v["file_ids"][0].as_u64().expect("the parent finds the cat");
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}"), Some(&fx.key), None).await;
    let all = &v["metadata"][0]["tags"]["616c6c206b6e6f776e2074616773"];
    assert_eq!(all["storage_tags"]["0"], json!(["red", "species:cat"]));
    assert_eq!(all["display_tags"]["0"], json!(["animal", "red", "species:feline"]));
    let (s, v, _, _) = call(&fx, "GET", &format!("/add_tags/get_siblings_and_parents?{}", q(&[("tags", json!(["species:cat"]))])), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v2, _, _) = call(&fx, "GET", "/get_services", Some(&fx.key), None).await;
    let tag_key = v2["services"].as_object().unwrap().values().find(|x| x["name"] == "my tags").unwrap()["service_key"].as_str().unwrap().to_string();
    let entry = &v["tags"]["species:cat"][&tag_key];
    assert_eq!(entry["ideal_tag"], "species:feline");
    assert_eq!(entry["ancestors"], json!(["animal"]));
    let (_, v, _, _) = call(&fx, "GET", &format!("/add_tags/search_tags?{}", q(&[("search", json!("species:")), ("tag_display_type", json!("display"))])), Some(&fx.key), None).await;
    assert_eq!(v["tags"][0]["value"], "species:feline");
}

#[tokio::test]
async fn content_rules_apply_to_the_compatible_api() {
    let fx = fixture();
    let user_key = fx.state.library.create_access_key("friend", &Permission::ALL, hyrust_core::Role::User).unwrap();
    fx.state
        .library
        .set_content_rules(hyrust_api_types::ContentRules {
            rules: vec![hyrust_api_types::ContentRule { id: 0, name: "no cats".into(), tags: vec!["species:cat".into()], scope: hyrust_api_types::RuleScope::Users }],
        })
        .unwrap();
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/search_files?{}", q(&[("tags", json!([]))])), Some(&fx.key), None).await;
    let admin_ids = v["file_ids"].as_array().unwrap().len();
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/search_files?{}", q(&[("tags", json!(["species:cat"]))])), Some(&fx.key), None).await;
    let cat = v["file_ids"][0].as_u64().unwrap();
    let (s, v, _, _) = call(&fx, "GET", &format!("/get_files/search_files?{}", q(&[("tags", json!([]))])), Some(&user_key), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ids = v["file_ids"].as_array().unwrap();
    assert_eq!(ids.len() + 1, admin_ids);
    assert!(!ids.iter().any(|i| i.as_u64() == Some(cat)));
    let (s, _, _, _) = call(&fx, "GET", &format!("/get_files/thumbnail?file_id={cat}"), Some(&user_key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}"), Some(&user_key), None).await;
    assert!(v["metadata"][0]["file_id"].is_null(), "hidden looks unknown: {v}");
    let (_, v, _, _) = call(&fx, "GET", &format!("/get_files/file_hashes?file_id={cat}&desired_hash_type=md5"), Some(&user_key), None).await;
    assert_eq!(v["hashes"], json!({}));

    let cat_url = "https://example.test/hidden-cat.png";
    let (_, d, _, _) = call(&fx, "GET", &format!("/get_files/file_metadata?file_id={cat}"), Some(&fx.key), None).await;
    let cat_hash = d["metadata"][0]["hash"].as_str().unwrap().to_string();
    let (s, _, _, _) = call(&fx, "POST", "/add_urls/associate_url", Some(&fx.key), Some(json!({ "hash": cat_hash, "url_to_add": cat_url }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _, _) = call(&fx, "GET", &format!("/add_urls/get_url_files?url={cat_url}"), Some(&user_key), None).await;
    assert_eq!(v["url_file_statuses"], json!([]));
}
