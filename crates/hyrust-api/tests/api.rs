//! End-to-end tests through the router with an in-memory request.

use std::io::Cursor;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use hyrust_api::{ApiConfig, AppState, router};
use hyrust_core::Permission;
use hyrust_library::{ImportOptions, Library};
use tower::ServiceExt;

fn png(w: u32, h: u32, seed: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x as u8).wrapping_mul(seed), y as u8, seed])
    });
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
    read_only_key: String,
}

fn fixture(no_auth: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::init(dir.path()).unwrap();
    let opts = ImportOptions {
        tags: vec!["species:cat".parse().unwrap(), "red".parse().unwrap()],
        ..Default::default()
    };
    lib.import_bytes(png(300, 200, 3), None, &opts).unwrap();
    lib.import_bytes(png(640, 480, 7), None, &ImportOptions::default())
        .unwrap();
    let key = lib.create_access_key("test", &Permission::ALL, hyrust_core::Role::Admin).unwrap();
    let read_only_key = lib
        .create_access_key("ro", &[Permission::SearchForAndFetchFiles], hyrust_core::Role::Admin)
        .unwrap();
    Fixture {
        _dir: dir,
        state: Arc::new({
            let library = Arc::new(lib);
            let fetcher = Arc::new(
                hyrust_net::Fetcher::new(hyrust_net::NetConfig {
                    per_domain_min_delay_ms: 0,
                    retries: 0,
                    ..Default::default()
                })
                .unwrap(),
            );
            let jobs = hyrust_jobs::Runner::new(Arc::clone(&library), fetcher, 1);
            jobs.start();
            let nexus = hyrust_api::nexus_for(&library, &jobs);
            AppState {
                library,
                config: ApiConfig { no_auth, ..Default::default() },
                jobs,
                hydrus: hyrust_api::hydrus::HydrusState::new(),
                metrics: Default::default(),
                setup: Default::default(),
                backup: Default::default(),
                guard: Default::default(),
                nexus,
            }
        }),
        key,
        read_only_key,
    }
}

async fn call(
    fx: &Fixture,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(k) = key {
        req = req.header("Hyrust-Access-Key", k);
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string()))
            .unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json, bytes)
}

#[tokio::test]
async fn only_the_owner_learns_the_servers_home_address() {
    let fx = fixture(false);
    let (status, _, _) = call(&fx, "GET", "/api/v1/server/local", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // an admin is not the owner
    let (status, _, _) = call(&fx, "GET", "/api/v1/server/local", Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // the owner's account, signed in
    fx.state.library.create_user(&owner_actor(), "boss", "password1", hyrust_core::Role::Owner).unwrap();
    let (_, login, _) = call(&fx, "POST", "/api/v1/auth/login", None, Some(serde_json::json!({"name": "boss", "password": "password1"}))).await;
    let as_owner = [("authorization", format!("Bearer {}", login["token"].as_str().unwrap()))];
    let (status, json, _) = call_with(&fx, "GET", "/api/v1/server/local", &as_owner, None).await;
    assert_eq!(status, StatusCode::OK);
    // the same every time while the server runs
    let instance = json["instance"].as_str().unwrap().to_string();
    assert_eq!(instance.len(), 32);
    let (_, again, _) = call_with(&fx, "GET", "/api/v1/server/local", &as_owner, None).await;
    assert_eq!(again["instance"], instance);
    // only home network addresses, never Tailscale's or loopback
    for a in json["addresses"].as_array().unwrap() {
        let host = a.as_str().unwrap().trim_start_matches("http://").trim_start_matches("https://").rsplit_once(':').unwrap().0.to_string();
        assert!(hyrust_api::discovery::is_local_network(host.parse().unwrap()), "{host}");
    }
    // the server proves it holds the key it gave the owner, to anyone,
    // without a key; the same key every time
    let key_hex = json["proof_key"].as_str().unwrap().to_string();
    assert_eq!(key_hex.len(), 64);
    assert_eq!(again["proof_key"], key_hex);
    let key: Vec<u8> = (0..64).step_by(2).map(|i| u8::from_str_radix(&key_hex[i..i + 2], 16).unwrap()).collect();
    let nonce = "abcdef0123456789abcdef";
    let (status, proved, _) = call(&fx, "GET", &format!("/api/v1/server/prove?nonce={nonce}"), None, None).await;
    assert_eq!(status, StatusCode::OK);
    let want = hyrust_api_types::to_hex(&hyrust_api_types::hmac_sha256(&key, format!("{}{nonce}", hyrust_api_types::PROOF_CONTEXT).as_bytes()));
    assert_eq!(proved["proof"], want);
    // a nonce too short to be one
    let (status, _, _) = call(&fx, "GET", "/api/v1/server/prove?nonce=abc", None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for (ip, local) in [("10.1.2.3", true), ("192.168.1.4", true), ("172.20.0.1", true), ("100.101.102.103", false), ("127.0.0.1", false), ("8.8.8.8", false)] {
        assert_eq!(hyrust_api::discovery::is_local_network(ip.parse().unwrap()), local, "{ip}");
    }
}

#[tokio::test]
async fn version_is_open_and_everything_else_needs_a_key() {
    let fx = fixture(false);
    let (status, json, _) = call(&fx, "GET", "/api/v1/version", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["api_version"], 1);
    // where the listeners are, so an app finds them by a bare name
    let (status, json, _) = call(&fx, "GET", "/api/v1/ports", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["api_version"], 1);
    let (status, _, _) = call(&fx, "GET", "/api/v1/stats", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = call(&fx, "GET", "/api/v1/stats", Some("deadbeef"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, json, _) = call(&fx, "GET", "/api/v1/verify", Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["permissions"].as_array().unwrap().len(), 14);
    // The same key in a Bearer header, and as a query parameter.
    let req = Request::builder()
        .uri("/api/v1/verify")
        .header(header::AUTHORIZATION, format!("Bearer {}", fx.key))
        .body(Body::empty())
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let (status, _, _) = call(
        &fx,
        "GET",
        &format!("/api/v1/verify?access_key={}", fx.read_only_key),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn permissions_are_enforced() {
    let fx = fixture(false);
    let (status, _, _) = call(&fx, "GET", "/api/v1/search", Some(&fx.read_only_key), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(
        &fx,
        "POST",
        "/api/v1/files/archive",
        Some(&fx.read_only_key),
        Some(serde_json::json!({"ids": [1]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(
        &fx,
        "GET",
        "/api/v1/access-keys",
        Some(&fx.read_only_key),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn search_detail_thumbnail_content() {
    let fx = fixture(true);
    let (status, json, _) = call(
        &fx,
        "GET",
        "/api/v1/search?q=species:cat&sort=size&order=asc",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["total"], 1);
    assert_eq!(json["files"][0]["mime"], "image/png");
    let id = json["ids"][0].as_u64().unwrap();

    let (status, json, _) = call(
        &fx,
        "POST",
        "/api/v1/search",
        None,
        Some(serde_json::json!({"terms": ["system:inbox"], "sort": "id"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["total"], 2);

    let (status, json, _) = call(&fx, "GET", &format!("/api/v1/files/{id}"), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["width"], 300);
    assert_eq!(json["tags"][0]["tags"].as_array().unwrap().len(), 2);
    assert_eq!(json["domains"].as_array().unwrap().len(), 1);

    let (status, _, bytes) = call(
        &fx,
        "GET",
        &format!("/api/v1/files/{id}/thumbnail"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&bytes[..4], b"RIFF");

    // The pack carries the same bytes for many ids in one response; unknown
    // ids are skipped rather than failing the whole request.
    let (status, _, pack) = call(
        &fx,
        "GET",
        &format!("/api/v1/files/thumbnails?ids={id},2,999999"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut pos = 0;
    let mut seen = Vec::new();
    while pos < pack.len() {
        let pid = u32::from_le_bytes(pack[pos..pos + 4].try_into().unwrap());
        let mlen = u16::from_le_bytes(pack[pos + 4..pos + 6].try_into().unwrap()) as usize;
        let mime = std::str::from_utf8(&pack[pos + 6..pos + 6 + mlen]).unwrap();
        let dlen =
            u32::from_le_bytes(pack[pos + 6 + mlen..pos + 10 + mlen].try_into().unwrap()) as usize;
        let data = &pack[pos + 10 + mlen..pos + 10 + mlen + dlen];
        assert_eq!(mime, "image/webp");
        if pid == id as u32 {
            assert_eq!(data, &bytes[..]);
        }
        seen.push(pid);
        pos += 10 + mlen + dlen;
    }
    assert_eq!(seen.len(), 2, "{seen:?}");

    let (status, _, bytes) = call(
        &fx,
        "GET",
        &format!("/api/v1/files/{id}/content"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(&bytes[1..4], b"PNG");

    let (status, _, _) = call(&fx, "GET", "/api/v1/files/999", None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn tags_archive_trash_and_upload() {
    let fx = fixture(true);
    let (_, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/1/tags",
        None,
        Some(serde_json::json!({"add": ["blue", "creator:alice"], "remove": ["red"]})),
    )
    .await;
    assert_eq!(json["changes"], 3);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?q=creator:*", None, None).await;
    assert_eq!(json["total"], 1);
    let (_, json, _) = call(
        &fx,
        "GET",
        "/api/v1/tags/autocomplete?prefix=bl",
        None,
        None,
    )
    .await;
    assert_eq!(json[0]["tag"], "blue");

    let (_, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/archive",
        None,
        Some(serde_json::json!({"ids": [1]})),
    )
    .await;
    assert_eq!(json["affected"], 1);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?q=system:archive", None, None).await;
    assert_eq!(json["total"], 1);

    let (_, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/trash",
        None,
        Some(serde_json::json!({"ids": [2], "reason": "test"})),
    )
    .await;
    assert_eq!(json["affected"], 1);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search", None, None).await;
    assert_eq!(json["total"], 1);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?file_domain=trash", None, None).await;
    assert_eq!(json["total"], 1);
    let (status, _, _) = call(
        &fx,
        "POST",
        "/api/v1/files/purge",
        None,
        Some(serde_json::json!({"ids": [2]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "purge needs confirm");
    let (_, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/purge",
        None,
        Some(serde_json::json!({"ids": [2], "confirm": true})),
    )
    .await;
    assert_eq!(json["purged"].as_array().unwrap().len(), 1);

    // Upload a new file with tags.
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/import/upload?tags=uploaded&tags=species:dog")
        .body(Body::from(png(120, 90, 11)))
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["result"]["status"], "added");
    assert_eq!(json["file"]["width"], 120);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?q=species:dog", None, None).await;
    assert_eq!(json["total"], 1);
}

#[tokio::test]
async fn all_known_tags_default_batch_edit_and_summary() {
    let fx = fixture(true);
    // Put a tag on file 2 in the second tag service ("downloader tags").
    let (status, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/tags",
        None,
        Some(serde_json::json!({"ids": [1, 2], "service": "downloader tags", "add": ["species:fox"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["changes"], 2);
    // Default search spans every tag service.
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?q=species:fox", None, None).await;
    assert_eq!(json["total"], 2);
    let (_, json, _) = call(
        &fx,
        "GET",
        "/api/v1/search?q=species:fox&tag_domain=my%20tags",
        None,
        None,
    )
    .await;
    assert_eq!(json["total"], 0);
    // Autocomplete counts files across services.
    let (_, json, _) = call(
        &fx,
        "GET",
        "/api/v1/tags/autocomplete?prefix=species",
        None,
        None,
    )
    .await;
    let fox = json
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["tag"] == "species:fox")
        .unwrap();
    assert_eq!(fox["count"], 2);
    // Summary over a selection.
    let (status, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/tags-summary",
        None,
        Some(serde_json::json!({"ids": [1, 2]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json[0]["tag"], "species:fox");
    assert_eq!(json[0]["count"], 2);
    let (_, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/tags-summary",
        None,
        Some(serde_json::json!({"ids": [1], "service": "my tags"})),
    )
    .await;
    assert_eq!(
        json.as_array().unwrap().len(),
        2,
        "species:cat and red from the fixture"
    );
}

#[tokio::test]
async fn jobs_queue_run_and_report() {
    use axum::routing::get;
    let fx = fixture(false);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            axum::Router::new().route(
                "/p.png",
                get(|| async { ([(header::CONTENT_TYPE, "image/png")], png(32, 32, 5)) }),
            ),
        )
        .await
        .unwrap()
    });
    let url = format!("http://{addr}/p.png");

    // Read-only keys cannot queue jobs.
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/jobs",
        Some(&fx.read_only_key),
        Some(serde_json::json!({ "kind": "import_urls", "urls": [url] })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Validation.
    let (st, j, _) = call(
        &fx,
        "POST",
        "/api/v1/jobs",
        Some(&fx.key),
        Some(serde_json::json!({ "kind": "import_urls", "urls": ["not a url"] })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{j}");
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/jobs",
        Some(&fx.key),
        Some(serde_json::json!({ "kind": "import_paths", "paths": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, j, _) = call(
        &fx,
        "POST",
        "/api/v1/jobs",
        Some(&fx.key),
        Some(serde_json::json!({
            "kind": "import_urls",
            "urls": [url, url],
            "tags": ["creator:net"],
            "archived": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{j}");
    let id = j["id"].as_u64().unwrap();
    assert_eq!(j["kind"], "import_urls");
    assert_eq!(j["total"], 1, "duplicate urls collapse: {j}");
    assert_eq!(j["params"]["tags"][0], "creator:net");

    let mut job = serde_json::Value::Null;
    for _ in 0..200 {
        let (st, j, _) = call(
            &fx,
            "GET",
            &format!("/api/v1/jobs/{id}"),
            Some(&fx.key),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        if matches!(j["state"].as_str(), Some("done" | "failed" | "cancelled")) {
            job = j;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["done"], 1);

    let (st, items, _) = call(
        &fx,
        "GET",
        &format!("/api/v1/jobs/{id}/items?status=done"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(items["total"], 1);
    let file_id = items["items"][0]["file_id"].as_u64().unwrap();
    assert_eq!(items["items"][0]["note"], "added");
    let (st, detail, _) = call(
        &fx,
        "GET",
        &format!("/api/v1/files/{file_id}"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["inbox"], false, "archived option honoured");
    assert_eq!(
        detail["urls"][0].as_str().unwrap(),
        format!("http://{addr}/p.png")
    );

    let (st, log, _) = call(
        &fx,
        "GET",
        &format!("/api/v1/jobs/{id}/log"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(log.as_array().unwrap().len() >= 2, "{log}");

    let (st, list, _) = call(&fx, "GET", "/api/v1/jobs", Some(&fx.key), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);

    // Finished jobs cannot be paused; they can be deleted.
    let (st, _, _) = call(
        &fx,
        "POST",
        &format!("/api/v1/jobs/{id}/pause"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, d, _) = call(
        &fx,
        "DELETE",
        &format!("/api/v1/jobs/{id}"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(d["deleted"], true);
    let (st, _, _) = call(
        &fx,
        "GET",
        &format!("/api/v1/jobs/{id}"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn downloaders_and_gallery_jobs() {
    let fx = fixture(false);
    let (st, d, _) = call(&fx, "GET", "/api/v1/downloaders", Some(&fx.key), None).await;
    assert_eq!(st, StatusCode::OK, "{d}");
    let gugs = d["gugs"].as_array().unwrap();
    assert!(
        gugs.iter()
            .any(|g| g["name"] == "e926.net tag search" && g["functional"] == true),
        "{d}"
    );
    assert!(d["url_classes"].as_u64().unwrap() >= 18);

    // Gallery jobs need a gug and a query.
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/jobs",
        Some(&fx.key),
        Some(serde_json::json!({ "kind": "gallery", "gug": "e926.net tag search" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/jobs",
        Some(&fx.key),
        Some(serde_json::json!({ "kind": "gallery", "gug": "nope", "query": "x" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Importing Hydrus objects needs manage-database rights and valid JSON.
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/downloaders/import",
        Some(&fx.read_only_key),
        Some(serde_json::json!({ "json": "[]" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/downloaders/import",
        Some(&fx.key),
        Some(serde_json::json!({ "json": "not json" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let gug = serde_json::json!([
        69,
        "test booru tag search",
        1,
        [
            "ab",
            "https://booru.test/posts?tags=%tags%",
            "%tags%",
            "+",
            "search tags",
            "a b"
        ]
    ]);
    let (st, r, _) = call(
        &fx,
        "POST",
        "/api/v1/downloaders/import",
        Some(&fx.key),
        Some(serde_json::json!({ "json": gug.to_string() })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["imported"], 1);
    assert!(
        r["downloaders"]["gugs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["name"] == "test booru tag search" && g["functional"] == false)
    );
    // The import is persisted for the next start.
    assert_eq!(fx.state.library.downloader_imports().unwrap().len(), 1);
}

#[tokio::test]
async fn subscriptions_crud_and_controls() {
    let fx = fixture(false);
    let body = serde_json::json!({
        "name": "safe pngs",
        "gug": "e926.net tag search",
        "queries": [{"text": "rating:safe type:png"}, {"text": ""}, {"text": "rating:safe type:gif", "name": "gifs", "tags": ["gif"]}],
        "check_period_secs": 7200,
        "initial_file_limit": 5,
        "periodic_file_limit": 20,
        "params": { "tags": ["from sub"] }
    });
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/subscriptions",
        Some(&fx.read_only_key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, s, _) = call(
        &fx,
        "POST",
        "/api/v1/subscriptions",
        Some(&fx.key),
        Some(body.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{s}");
    let id = s["id"].as_u64().unwrap();
    assert_eq!(
        s["queries"].as_array().unwrap().len(),
        2,
        "blank query dropped: {s}"
    );
    assert_eq!(s["queries"][0]["enabled"], true);
    assert_eq!(s["params"]["tags"][0], "from sub");

    let bad = serde_json::json!({ "name": "x", "gug": "nope", "queries": [{"text": "a"}] });
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/subscriptions",
        Some(&fx.key),
        Some(bad),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Pause, then the scheduler must leave it alone; resume; run now.
    let (st, p, _) = call(
        &fx,
        "POST",
        &format!("/api/v1/subscriptions/{id}/pause"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(p["paused"], true);
    let (st, r, _) = call(
        &fx,
        "POST",
        &format!("/api/v1/subscriptions/{id}/resume"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r["paused"], false);
    let (st, _, _) = call(
        &fx,
        "POST",
        &format!("/api/v1/subscriptions/{id}/run"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Edit: unchanged query keeps its state, new query is added.
    let edited = serde_json::json!({
        "name": "safe pngs and jpgs",
        "gug": "e926.net tag search",
        "queries": [{"text": "rating:safe type:png"}, {"text": "rating:safe type:jpg"}],
        "check_period_secs": 3600,
        "initial_file_limit": 5,
        "periodic_file_limit": 20,
        "paused": true,
        "params": {}
    });
    let (st, e, _) = call(
        &fx,
        "PUT",
        &format!("/api/v1/subscriptions/{id}"),
        Some(&fx.key),
        Some(edited),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{e}");
    assert_eq!(e["name"], "safe pngs and jpgs");
    assert_eq!(e["paused"], true);
    let q: Vec<&str> = e["queries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["text"].as_str().unwrap())
        .collect();
    assert_eq!(q, vec!["rating:safe type:png", "rating:safe type:jpg"]);

    let (st, list, _) = call(&fx, "GET", "/api/v1/subscriptions", Some(&fx.key), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (st, d, _) = call(
        &fx,
        "DELETE",
        &format!("/api/v1/subscriptions/{id}"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(d["deleted"], true);
    let (st, _, _) = call(
        &fx,
        "GET",
        &format!("/api/v1/subscriptions/{id}"),
        Some(&fx.key),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Clients cannot queue subscription checks by hand.
    let (st, _, _) = call(
        &fx,
        "POST",
        "/api/v1/jobs",
        Some(&fx.key),
        Some(serde_json::json!({ "kind": "subscription", "gug": "e926.net tag search", "query": "x" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn pages_are_stored_and_serve_their_files() {
    let fx = fixture(false);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?sort=id", Some(&fx.key), None).await;
    let ids: Vec<u64> = json["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    let (a, b) = (ids[1], ids[0]); // ascending: a < b

    // Read-only keys may read pages but not write them.
    let body = serde_json::json!({
        "position": 1, "kind": "search", "name": "by id",
        "query": { "terms": [], "file_domain": "my files", "sort": "id", "descending": false }
    });
    let (status, _, _) = call(&fx, "PUT", "/api/v1/pages/p1", Some(&fx.read_only_key), Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, json, _) = call(&fx, "PUT", "/api/v1/pages/p1?client=tab-1", Some(&fx.key), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["name"], "by id");
    let (status, json, _) = call(&fx, "GET", "/api/v1/pages/p1/files?limit=1", Some(&fx.read_only_key), None).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["total"], 2);
    assert_eq!(json["ids"], serde_json::json!([a]));
    assert_eq!(json["files"][0]["id"], a);
    let (_, _, _) = call(
        &fx,
        "PUT",
        "/api/v1/pages/p0",
        Some(&fx.key),
        Some(serde_json::json!({ "position": 0, "kind": "search", "name": "inbox", "query": { "terms": ["system:inbox"] } })),
    )
    .await;
    let (_, json, _) = call(&fx, "GET", "/api/v1/pages", Some(&fx.key), None).await;
    let names: Vec<&str> = json.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["inbox", "by id"], "tab order follows position");
    let (status, json, _) = call(&fx, "DELETE", "/api/v1/pages/p1", Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["deleted"], true);
    let (status, _, _) = call(&fx, "GET", "/api/v1/pages/p1", Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = call(&fx, "PUT", "/api/v1/pages/bad%20id", Some(&fx.key), Some(serde_json::json!({ "position": 0, "kind": "search", "name": "x" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let _ = b;
}

#[tokio::test]
async fn arranging_moves_files_in_import_time_order_everywhere() {
    let fx = fixture(false);
    // Five more files imported in one burst, sharing a millisecond or two.
    for seed in 10..15u8 {
        fx.state
            .library
            .import_bytes(png(40, 40, seed), None, &ImportOptions::default())
            .unwrap();
    }
    async fn newest_first(fx: &Fixture) -> Vec<u32> {
        let (_, json, _) = call(fx, "GET", "/api/v1/search?sort=import_time&order=desc", Some(&fx.key), None).await;
        json["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect()
    }
    let before = newest_first(&fx).await;
    assert_eq!(before.len(), 7);
    // Move the oldest two (the first fixture files) to sit right after the
    // newest one, keeping their relative order.
    let (x, y) = (before[5], before[6]);
    let (status, _, _) = call(
        &fx,
        "POST",
        "/api/v1/files/arrange",
        Some(&fx.read_only_key),
        Some(serde_json::json!({ "ids": [x, y], "anchor": before[0], "place": "older" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "arranging needs edit times");
    let (status, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/arrange",
        Some(&fx.key),
        Some(serde_json::json!({ "ids": [x, y], "anchor": before[0], "place": "older" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert!(json["times"].as_array().unwrap().len() >= 2);
    let after = newest_first(&fx).await;
    assert_eq!(after[0], before[0]);
    assert_eq!(&after[1..3], &[x, y], "{after:?}");
    assert_eq!(&after[3..], &before[1..5], "the rest keeps its order: {after:?}");
    // The order shows through plain file detail too: x is newer than y now.
    let (_, dx, _) = call(&fx, "GET", &format!("/api/v1/files/{x}"), Some(&fx.key), None).await;
    let (_, dy, _) = call(&fx, "GET", &format!("/api/v1/files/{y}"), Some(&fx.key), None).await;
    assert!(dx["import_time_ms"].as_u64().unwrap() > dy["import_time_ms"].as_u64().unwrap());
    // Newer than the newest file: becomes the top.
    let (status, _, _) = call(
        &fx,
        "POST",
        "/api/v1/files/arrange",
        Some(&fx.key),
        Some(serde_json::json!({ "ids": [y], "anchor": after[0], "place": "newer" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let again = newest_first(&fx).await;
    assert_eq!(again[0], y);
    assert_eq!(again[1], after[0]);
    // Moving a file onto itself is a no-op, unknown files are 404.
    let (status, json, _) = call(&fx, "POST", "/api/v1/files/arrange", Some(&fx.key), Some(serde_json::json!({ "ids": [y], "anchor": y, "place": "newer" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["times"].as_array().unwrap().len(), 0);
    let (status, _, _) = call(&fx, "POST", "/api/v1/files/arrange", Some(&fx.key), Some(serde_json::json!({ "ids": [424242], "anchor": y, "place": "newer" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn events_stream_announces_changes() {
    let fx = fixture(false);
    let mut rx = fx.state.library.subscribe();
    // A page write by "tab-1" is announced with that client, and an archive
    // with the files it touched.
    let (status, _, _) = call(
        &fx,
        "PUT",
        "/api/v1/pages/p1?client=tab-1",
        Some(&fx.key),
        Some(serde_json::json!({ "position": 0, "kind": "search", "name": "n" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ev = rx.recv().await.unwrap();
    assert_eq!(ev.client.as_deref(), Some("tab-1"));
    assert_eq!(ev.change, hyrust_api_types::Change::PageChanged { id: "p1".into() });
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?sort=id", Some(&fx.key), None).await;
    let first = json["ids"][0].as_u64().unwrap() as u32;
    let (status, _, _) = call(&fx, "POST", "/api/v1/files/archive", Some(&fx.key), Some(serde_json::json!({ "ids": [first] }))).await;
    assert_eq!(status, StatusCode::OK);
    let ev = rx.recv().await.unwrap();
    assert_eq!(
        ev.change,
        hyrust_api_types::Change::FilesChanged { ids: vec![first], field: hyrust_api_types::ChangedField::Inbox }
    );
    assert!(ev.seq >= 2);

    // The same over HTTP: the stream opens with a hello, then carries the
    // next change.
    let req = Request::builder()
        .uri(format!("/api/v1/events?access_key={}", fx.read_only_key))
        .body(Body::empty())
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/event-stream"));
    let mut body = res.into_body();
    let mut text = String::new();
    let hello = body.frame().await.unwrap().unwrap();
    text.push_str(std::str::from_utf8(hello.data_ref().unwrap()).unwrap());
    assert!(text.starts_with("event: hello"), "{text}");
    fx.state.library.set_inbox(&[hyrust_core::FileId::new(first)], true).unwrap();
    loop {
        let frame = body.frame().await.unwrap().unwrap();
        text.push_str(std::str::from_utf8(frame.data_ref().unwrap()).unwrap());
        if text.contains("event: files_changed") {
            break;
        }
    }
    assert!(text.contains("\"field\":\"inbox\""), "{text}");
    // Reading events needs a key.
    let req = Request::builder().uri("/api/v1/events").body(Body::empty()).unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn activity_reports_todays_imports_and_storage() {
    let fx = fixture(false);
    let (status, json, _) = call(&fx, "GET", "/api/v1/stats/activity?days=30", Some(&fx.read_only_key), None).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["days"], 30);
    let daily = json["daily"].as_array().unwrap();
    let names: Vec<&str> = daily.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["imported", "trashed", "purged", "tag_events", "games_added", "stories_added"]);
    assert_eq!((json["content"]["games"]["games"].as_u64(), json["content"]["stories"]["stories"].as_u64()), (Some(0), Some(0)));
    assert!(json["content"]["growth"].as_array().unwrap().is_empty());
    let imported = daily[0]["values"].as_array().unwrap();
    assert_eq!(imported.len(), 30);
    assert_eq!(imported[29], 2, "both fixture files were imported today");
    let tags = daily[3]["values"].as_array().unwrap();
    assert_eq!(tags[29], 2, "two mapping events today");
    assert_eq!(json["growth"].as_array().unwrap().len(), 1);
    assert_eq!(json["growth"][0]["cumulative"], 2);
    assert!(json["bytes_total"].as_u64().unwrap() > 0);
    assert_eq!(json["bytes_by_kind"][0]["name"], "image");
    assert_eq!(json["bytes_by_kind"][0]["files"], 2);
    // Trash one: a deletion shows up today.
    let (_, s, _) = call(&fx, "GET", "/api/v1/search?sort=id", Some(&fx.key), None).await;
    let first = s["ids"][0].clone();
    call(&fx, "POST", "/api/v1/files/trash", Some(&fx.key), Some(serde_json::json!({ "ids": [first] }))).await;
    let (_, json, _) = call(&fx, "GET", "/api/v1/stats/activity?days=1", Some(&fx.key), None).await;
    assert_eq!(json["daily"][1]["values"][0], 1);
    assert_eq!(json["deletions"], 1);
}

/// The statistics count games and stories beside the files, as the caller
/// may see them.
#[tokio::test]
async fn activity_counts_games_and_stories() {
    use serde_json::json;
    let fx = fixture(false);
    for body in [json!({"title": "Alpha", "engine": "renpy", "favourite": true}), json!({"title": "Beta", "engine": "renpy"}), json!({"title": "Gamma", "engine": "unity"})] {
        let (s, g, _) = call(&fx, "POST", "/api/v1/nexus/games", Some(&fx.key), Some(body)).await;
        assert_eq!(s, StatusCode::OK, "{g}");
    }
    for (n, author) in [(1, "someone"), (2, "someone"), (3, "another")] {
        let page = json!({
            "site": "ao3",
            "source_url": format!("https://archiveofourown.org/works/{n}"),
            "title": format!("Invented {n}"),
            "author": author,
            "chapters": [{"ckey": "c1", "idx": 0, "title": "One", "content": "<p>Hello there</p>"}, {"ckey": "c2", "idx": 1, "title": "Two", "content": "<p>and again</p>"}],
        });
        let (s, saved, _) = call(&fx, "POST", "/api/v1/vellum/save", Some(&fx.key), Some(page)).await;
        assert_eq!(s, StatusCode::OK, "{saved}");
    }
    let (s, a, _) = call(&fx, "GET", "/api/v1/stats/activity?days=7", Some(&fx.read_only_key), None).await;
    assert_eq!(s, StatusCode::OK, "{a}");
    let (games, stories) = (&a["content"]["games"], &a["content"]["stories"]);
    assert_eq!((games["games"].as_u64(), games["favourites"].as_u64(), games["installed"].as_u64(), games["kept"].as_u64()), (Some(3), Some(1), Some(0), Some(0)));
    assert_eq!(games["engines"], json!([{"name": "renpy", "count": 2}, {"name": "unity", "count": 1}]));
    assert_eq!((stories["stories"].as_u64(), stories["chapters"].as_u64(), stories["authors"].as_u64()), (Some(3), Some(6), Some(2)));
    assert_eq!(stories["sites"], json!([{"name": "ao3", "count": 3}]));
    assert!(stories["words"].as_u64().unwrap() > 0 && games["newest_ms"].as_u64().is_some());
    // added today, and there since this month
    let day = |name: &str| a["daily"].as_array().unwrap().iter().find(|d| d["name"] == name).map(|d| d["values"][6].clone());
    assert_eq!((day("games_added"), day("stories_added")), (Some(json!(3)), Some(json!(3))));
    let growth = a["content"]["growth"].as_array().unwrap();
    assert_eq!((growth.len(), growth[0]["games"].as_u64(), growth[0]["stories"].as_u64()), (1, Some(3), Some(3)));
}

async fn stats(fx: &Fixture) -> serde_json::Value {
    call(fx, "GET", "/api/v1/stats", Some(&fx.key), None).await.1
}

#[tokio::test]
async fn stats_count_held_files_not_records_of_deleted_ones() {
    let fx = fixture(false);
    let k = Some(fx.key.as_str());
    let s = stats(&fx).await;
    assert_eq!((s["files"].as_u64(), s["inbox"].as_u64(), s["archive"].as_u64(), s["known_files"].as_u64()), (Some(2), Some(2), Some(0), Some(2)));
    // Archive file 1, trash file 2: the trash holds it, but neither the
    // inbox nor the archive counts it, though it keeps its inbox flag.
    call(&fx, "POST", "/api/v1/files/archive", k, Some(serde_json::json!({ "ids": [1] }))).await;
    call(&fx, "POST", "/api/v1/files/trash", k, Some(serde_json::json!({ "ids": [2] }))).await;
    let s = stats(&fx).await;
    assert_eq!((s["files"].as_u64(), s["inbox"].as_u64(), s["archive"].as_u64(), s["known_files"].as_u64()), (Some(2), Some(0), Some(1), Some(2)));
    // Purged, file 2 is only a record: not a file, not in the inbox, not in
    // the storage total or the type counts.
    let (status, json, _) = call(&fx, "POST", "/api/v1/files/purge", k, Some(serde_json::json!({ "ids": [2], "confirm": true }))).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let s = stats(&fx).await;
    assert_eq!((s["files"].as_u64(), s["inbox"].as_u64(), s["archive"].as_u64(), s["known_files"].as_u64()), (Some(1), Some(0), Some(1), Some(2)));
    let mimes: u64 = s["mimes"].as_array().unwrap().iter().map(|m| m["files"].as_u64().unwrap()).sum();
    assert_eq!(mimes, 1);
    let (_, a, _) = call(&fx, "GET", "/api/v1/stats/activity?days=1", k, None).await;
    assert_eq!(a["bytes_by_kind"][0]["files"], 1);
}

#[tokio::test]
async fn deleted_files_are_listed_asked_for_again_and_let_back_in() {
    let fx = fixture(false);
    let k = Some(fx.key.as_str());
    call(&fx, "POST", "/api/v1/files/trash", k, Some(serde_json::json!({ "ids": [2] }))).await;
    call(&fx, "POST", "/api/v1/files/purge", k, Some(serde_json::json!({ "ids": [2], "confirm": true }))).await;
    let (_, found, _) = call(&fx, "POST", "/api/v1/search", k, Some(serde_json::json!({ "terms": [], "file_domain": "deleted" }))).await;
    assert_eq!(found["ids"], serde_json::json!([2]), "{found}");

    // it has no link, and file 1 is not deleted: nothing to download
    let ask = serde_json::json!({ "ids": [1, 2] });
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/download-again", k, Some(ask.clone())).await;
    assert_eq!((s, &v["job"], &v["without_link"], &v["still_here"]), (StatusCode::OK, &serde_json::Value::Null, &1.into(), &1.into()), "{v}");
    fx.state.library.add_file_urls(hyrust_core::FileId::new(2), &["http://127.0.0.1:9/2.png".to_string()]).unwrap();
    let (_, v, _) = call(&fx, "POST", "/api/v1/files/download-again", k, Some(ask)).await;
    assert_eq!((&v["job"]["total"], &v["without_link"]), (&1.into(), &0.into()), "{v}");

    // the switch: an upload of the same file is left out, then let in
    let upload = async || {
        let req = Request::builder().method("POST").uri("/api/v1/import/upload").header("Hyrust-Access-Key", &fx.key).body(Body::from(png(640, 480, 7))).unwrap();
        let body = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap().into_body();
        serde_json::from_slice::<serde_json::Value>(&body.collect().await.unwrap().to_bytes()).unwrap()
    };
    let v = upload().await;
    assert!(v.to_string().contains("skipped_deleted"), "{v}");
    let (s, v, _) = call(&fx, "PUT", "/api/v1/import/deleted", k, Some(serde_json::json!({ "enabled": true }))).await;
    assert_eq!((s, &v["enabled"]), (StatusCode::OK, &true.into()));
    assert_eq!(stats(&fx).await["deleted_let_in"], true);
    let v = upload().await;
    assert!(v.to_string().contains("restored"), "{v}");
    let (_, found, _) = call(&fx, "POST", "/api/v1/search", k, Some(serde_json::json!({ "terms": [], "file_domain": "deleted" }))).await;
    assert_eq!(found["ids"], serde_json::json!([]), "{found}");

    // someone who may only look may do neither
    for (method, path, body) in [("PUT", "/api/v1/import/deleted", serde_json::json!({ "enabled": false })), ("POST", "/api/v1/files/download-again", serde_json::json!({ "ids": [1] }))] {
        assert_eq!(call(&fx, method, path, Some(&fx.read_only_key), Some(body)).await.0, StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn a_page_scope_holds_when_its_terms_are_cleared() {
    let fx = fixture(false);
    let k = Some(fx.key.as_str());
    call(&fx, "POST", "/api/v1/files/archive", k, Some(serde_json::json!({ "ids": [1] }))).await;
    let total = |scope: Option<&'static str>| {
        let fx = &fx;
        async move {
            let mut query = serde_json::json!({ "terms": [], "file_domain": "my files", "sort": "id" });
            if let Some(s) = scope {
                query["scope"] = serde_json::json!(s);
            }
            let body = serde_json::json!({ "position": 0, "kind": "search", "name": "inbox", "query": query });
            let (status, json, _) = call(fx, "PUT", "/api/v1/pages/s1", Some(&fx.key), Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{json}");
            let (_, json, _) = call(fx, "GET", "/api/v1/pages/s1/files?limit=10", Some(&fx.key), None).await;
            (json["total"].as_u64().unwrap(), json["ids"].clone())
        }
    };
    // no terms: the scope alone decides
    assert_eq!(total(Some("inbox")).await, (1, serde_json::json!([2])));
    assert_eq!(total(Some("archive")).await, (1, serde_json::json!([1])));
    assert_eq!(total(Some("all")).await.0, 2);
    // a page saved before scopes has none and shows everything
    assert_eq!(total(None).await.0, 2);
    let (_, json, _) = call(&fx, "GET", "/api/v1/pages/s1", Some(&fx.key), None).await;
    assert_eq!(json["query"]["scope"], serde_json::Value::Null);
    // and a search takes the scope beside its terms
    let (_, json, _) = call(&fx, "POST", "/api/v1/search", k, Some(serde_json::json!({ "terms": [], "scope": "archive" }))).await;
    assert_eq!(json["total"], 1);
}

#[tokio::test]
async fn hybooru_compatible_api_serves_a_booru_front_end() {
    let fx = fixture(false);
    let k = Some(fx.read_only_key.as_str());
    // guests browse the booru while the owner allows it, and only the booru
    let (status, _, _) = call(&fx, "GET", "/api/v1/hybooru/api/post", None, None).await;
    assert_eq!(status, StatusCode::OK, "guests may browse");
    let (status, _, _) = call(&fx, "GET", "/api/v1/search", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "but not the rest of the API");
    let mut s = fx.state.library.account_settings().unwrap();
    s.guest_browse = false;
    fx.state.library.set_account_settings(&hyrust_library::accounts::Actor::local(), s).unwrap();
    let (status, _, _) = call(&fx, "GET", "/api/v1/hybooru/api/post", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "guests off: a key or sign-in is required");

    let (status, list, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?query=&page=0", k, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 2);
    assert_eq!(list["pageSize"], 72);
    let posts = list["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0]["extension"], ".png");
    let sidebar = list["tags"].as_array().unwrap();
    assert!(sidebar.iter().any(|t| t[0] == "species:cat" && t[1] == 1), "{list}");
    assert_eq!(posts[0]["mime"], "image/png");
    assert!(posts[0]["posted"].as_str().unwrap().ends_with('Z'));
    let (_, page1, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?page=1", k, None).await;
    assert_eq!(page1["posts"].as_array().unwrap().len(), 0);
    assert!(page1.get("tags").is_none(), "only the first page lists tags");

    // tags go out with underscores and come back in through queries
    let (_, cats, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?query=species:cat%20order:id_asc", k, None).await;
    assert_eq!(cats["total"], 1);
    let id = cats["posts"][0]["id"].as_u64().unwrap();
    let hash = cats["posts"][0]["hash"].as_str().unwrap().to_string();
    let (_, none, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?query=-red", k, None).await;
    assert_eq!(none["total"], 1);
    let (status, post, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/post/{id}"), k, None).await;
    assert_eq!(status, StatusCode::OK, "{post}");
    assert_eq!(post["tags"]["species:cat"], 1);
    assert_eq!(post["tags"]["red"], 1);
    assert_eq!(post["width"], 300);
    assert!(post["sources"].is_array());
    let (status, _, _) = call(&fx, "GET", "/api/v1/hybooru/api/post/999", k, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (_, ids, _) = call(&fx, "GET", "/api/v1/hybooru/api/ids?query=species:cat", k, None).await;
    assert_eq!(ids["ids"], serde_json::json!([id]));
    let (_, ids, _) = call(&fx, "GET", "/api/v1/hybooru/api/ids?query=", k, None).await;
    assert_eq!(ids["ids"], serde_json::json!([]));
    let (status, ids, _) = call(&fx, "GET", "/api/v1/hybooru/api/ids?query=system:bogus%3E", k, None).await;
    assert_eq!((status, ids["ids"].clone()), (StatusCode::OK, serde_json::json!([])), "an unreadable query finds nothing");
    assert!(post.get("has_audio").is_some() && post.get("frames").is_some());
    let (_, tags, _) = call(&fx, "GET", "/api/v1/hybooru/api/tags?query=*re*", k, None).await;
    assert_eq!(tags["tags"]["red"], 1, "{tags}");

    // files by hash, with byte ranges; thumbnails
    let (status, _, bytes) = call(&fx, "GET", &format!("/api/v1/hybooru/files/f{hash}.png"), k, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(bytes.starts_with(b"\x89PNG"));
    let req = Request::builder()
        .uri(format!("/api/v1/hybooru/files/f{hash}.png"))
        .header("Hyrust-Access-Key", fx.read_only_key.as_str())
        .header(header::RANGE, "bytes=0-3")
        .body(Body::empty())
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(res.into_body().collect().await.unwrap().to_bytes().len(), 4);
    let (status, _, thumb) = call(&fx, "GET", &format!("/api/v1/hybooru/files/t{hash}.thumbnail"), k, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!thumb.is_empty());
    let (status, _, _) = call(&fx, "GET", &format!("/api/v1/hybooru/files/f{}.png", "0".repeat(64)), k, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

async fn call_with(
    fx: &Fixture,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value, axum::http::HeaderMap) {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let req = match body {
        Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null), headers)
}

#[tokio::test]
async fn accounts_sign_up_sign_in_and_roles_over_the_api() {
    use serde_json::json;
    let fx = fixture(false);
    let admin_key = Some(fx.key.as_str());

    // the sign-in page's facts are public
    let (status, cfg, _) = call(&fx, "GET", "/api/v1/auth/config", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((cfg["guest_browse"].clone(), cfg["has_owner"].clone()), (json!(true), json!(false)));

    // an admin key claims ownership once
    let (status, owner, _) =
        call(&fx, "POST", "/api/v1/auth/claim-owner", admin_key, Some(json!({"name": "boss", "password": "correct horse"}))).await;
    assert_eq!(status, StatusCode::OK, "{owner}");
    assert_eq!(owner["role"], "owner");
    let (status, _, _) =
        call(&fx, "POST", "/api/v1/auth/claim-owner", admin_key, Some(json!({"name": "boss2", "password": "correct horse"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // sign-up without a code waits: the account is unverified. It can sign
    // in, and like a guest it browses the booru and nothing else.
    let (status, out, _) = call(&fx, "POST", "/api/v1/auth/signup", None, Some(json!({"name": "newbie", "password": "password1"}))).await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!((out["pending"].clone(), out["user"]["role"].clone()), (json!(true), json!("unverified")));
    let newbie = out["user"]["id"].as_u64().unwrap();
    let (status, login, _) = call(&fx, "POST", "/api/v1/auth/login", None, Some(json!({"name": "newbie", "password": "password1"}))).await;
    assert_eq!(status, StatusCode::OK, "{login}");
    let as_newbie = [("cookie", format!("hyrust_session={}", login["token"].as_str().unwrap()))];
    let (_, me, _) = call_with(&fx, "GET", "/api/v1/auth/me", &as_newbie, None).await;
    assert_eq!((me["kind"].clone(), me["role"].clone()), (json!("session"), json!("unverified")));
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/stats", &as_newbie, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the management API is not for the unverified");
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/hybooru/api/post?pageSize=1", &as_newbie, None).await;
    assert_eq!(status, StatusCode::OK, "guests may browse here, so may the unverified");

    // the owner signs in: a token and a cookie
    let (status, login, headers) =
        call_with(&fx, "POST", "/api/v1/auth/login", &[], Some(json!({"name": "boss", "password": "correct horse"}))).await;
    assert_eq!(status, StatusCode::OK);
    let token = login["token"].as_str().unwrap().to_string();
    let cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
    assert!(cookie.starts_with(&format!("hyrust_session={token}")) && cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    let as_owner = [("cookie", format!("hyrust_session={token}"))];
    let (_, me, _) = call_with(&fx, "GET", "/api/v1/auth/me", &as_owner, None).await;
    assert_eq!((me["kind"].clone(), me["role"].clone()), (json!("session"), json!("owner")));
    // a session is as good as a key for the rest of the API
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/stats", &as_owner, None).await;
    assert_eq!(status, StatusCode::OK);

    // the owner approves, makes an invite, and makes an admin
    let (status, approved, _) = call_with(&fx, "POST", &format!("/api/v1/users/{newbie}/approve"), &as_owner, None).await;
    assert_eq!((status, approved["role"].clone()), (StatusCode::OK, json!("user")));
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/stats", &as_newbie, None).await;
    assert_eq!(status, StatusCode::OK, "approved: a user, in the same session");
    let (_, inv, _) = call_with(&fx, "POST", "/api/v1/invites", &as_owner, Some(json!({"max_uses": 1, "note": "one friend"}))).await;
    let code = inv["code"].as_str().unwrap().to_string();
    let (_, out, _) =
        call(&fx, "POST", "/api/v1/auth/signup", None, Some(json!({"name": "friend", "password": "password1", "invite": code}))).await;
    assert_eq!(out["pending"], false, "a code skips approval");
    let (_, out, _) =
        call(&fx, "POST", "/api/v1/auth/signup", None, Some(json!({"name": "friend2", "password": "password1", "invite": code}))).await;
    assert!(out["pending"].is_null(), "the code is used up: {out}");
    let (status, anna, _) = call_with(&fx, "POST", "/api/v1/users", &as_owner, Some(json!({"name": "anna", "password": "password1", "role": "admin"}))).await;
    assert_eq!(status, StatusCode::OK, "{anna}");

    // an admin elevates a user to moderator, not to admin
    let (_, login, _) = call(&fx, "POST", "/api/v1/auth/login", None, Some(json!({"name": "anna", "password": "password1"}))).await;
    let as_admin = [("authorization", format!("Bearer {}", login["token"].as_str().unwrap()))];
    let (status, u, _) = call_with(&fx, "PATCH", &format!("/api/v1/users/{newbie}"), &as_admin, Some(json!({"role": "moderator"}))).await;
    assert_eq!((status, u["role"].clone()), (StatusCode::OK, json!("moderator")));
    let (status, _, _) = call_with(&fx, "PATCH", &format!("/api/v1/users/{newbie}"), &as_admin, Some(json!({"role": "admin"}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // several changes at once: one refused, none is made, and nobody is signed out
    let both = Some(json!({"password": "changed-after-all", "role": "admin"}));
    let (status, _, _) = call_with(&fx, "PATCH", &format!("/api/v1/users/{newbie}"), &as_admin, both).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/auth/me", &as_newbie, None).await;
    assert_eq!(status, StatusCode::OK);
    // one's own password is not changed this way, without the present one
    let (_, me, _) = call_with(&fx, "GET", "/api/v1/auth/me", &as_owner, None).await;
    let (_, all, _) = call_with(&fx, "GET", "/api/v1/users", &as_owner, None).await;
    let boss = all.as_array().unwrap().iter().find(|u| u["name"] == me["name"]).unwrap()["id"].as_u64().unwrap();
    let (status, v, _) = call_with(&fx, "PATCH", &format!("/api/v1/users/{boss}"), &as_owner, Some(json!({"password": "stolen-session"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/auth/me", &as_owner, None).await;
    assert_eq!(status, StatusCode::OK);

    // a page of another site changes nothing through the owner's browser
    let from = |origin: &str| [("cookie", format!("hyrust_session={token}")), ("host", "nas.lan:8787".into()), ("origin", origin.to_string())];
    for (origin, want) in [("http://evil.example", StatusCode::FORBIDDEN), ("http://nas.lan:9000", StatusCode::FORBIDDEN), ("http://nas.lan:8787", StatusCode::OK)] {
        let (status, v, _) = call_with(&fx, "POST", "/api/v1/invites", &from(origin), Some(json!({"max_uses": 1}))).await;
        assert_eq!(status, want, "{origin}: {v}");
    }
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/stats", &from("http://evil.example"), None).await;
    assert_eq!(status, StatusCode::OK, "reading is the browser's to keep from them");

    // a plain user sees the booru but manages nothing and cannot import
    let (_, login, _) = call(&fx, "POST", "/api/v1/auth/login", None, Some(json!({"name": "friend", "password": "password1"}))).await;
    let as_user = [("cookie", format!("hyrust_session={}", login["token"].as_str().unwrap()))];
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/hybooru/api/post", &as_user, None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/users", &as_user, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call_with(&fx, "POST", "/api/v1/files/archive", &as_user, Some(json!({"ids": [1]}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // signing out ends the session
    let (status, _, headers) = call_with(&fx, "POST", "/api/v1/auth/logout", &as_owner, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("Max-Age=0"));
    let (status, _, _) = call_with(&fx, "GET", "/api/v1/stats", &as_owner, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

fn owner_actor() -> hyrust_library::accounts::Actor {
    hyrust_library::accounts::Actor::local()
}

#[tokio::test]
async fn trusted_proxy_headers_sign_people_in_only_from_the_proxy() {
    use axum::extract::ConnectInfo;
    use hyrust_api::tls::PeerAddr;
    let fx = fixture(false);
    let mut id = fx.state.library.identity_settings().unwrap();
    id.proxy.enabled = true;
    id.proxy.trusted = vec!["10.0.0.5".into()];
    id.proxy.roles.moderators = vec!["mods".into()];
    id.proxy.roles.users = vec!["family".into()];
    id.proxy.roles.require_group = true;
    fx.state.library.set_identity_settings(&owner_actor(), id).unwrap();

    let me = |from: &str, user: &str, groups: &str| {
        let mut req = Request::builder().uri("/api/v1/auth/me").header("Remote-User", user).header("Remote-Groups", groups).body(Body::empty()).unwrap();
        req.extensions_mut().insert(ConnectInfo(PeerAddr(format!("{from}:40000").parse().unwrap())));
        let state = Arc::clone(&fx.state);
        async move {
            let res = router(state).oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default())
        }
    };
    let (status, who) = me("10.0.0.5", "carol", "family,mods").await;
    assert_eq!(status, StatusCode::OK, "{who}");
    assert_eq!((who["kind"].as_str(), who["role"].as_str(), who["name"].as_str()), (Some("session"), Some("moderator"), Some("carol")));
    // the same headers from anywhere else are ignored
    let (status, _) = me("10.0.0.9", "carol", "mods").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // a person in no allowed group is refused
    let (status, _) = me("10.0.0.5", "mallory", "strangers").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // the proxy cannot make an owner, even of a name the owner holds
    fx.state.library.create_user(&owner_actor(), "boss", "password1", hyrust_core::Role::Owner).unwrap();
    let (_, who) = me("10.0.0.5", "boss", "mods").await;
    assert_eq!((who["role"].as_str(), who["name"].as_str()), (Some("moderator"), Some("boss-2")));
}

#[tokio::test]
async fn role_sync_over_the_api() {
    use serde_json::json;
    let fx = fixture(false);
    let mut id = fx.state.library.identity_settings().unwrap();
    id.sync.push(hyrust_api_types::SyncSource { name: "ldap".into(), key_prefix: fx.key[..8].to_string(), max_role: hyrust_core::Role::Admin });
    fx.state.library.set_identity_settings(&owner_actor(), id).unwrap();
    let body = json!({"source": "ldap", "users": [{"name": "amy", "role": "admin"}, {"name": "bo", "role": "user", "disabled": true}], "prune": false});
    let (status, report, _) = call(&fx, "POST", "/api/v1/accounts/sync", Some(&fx.read_only_key), Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another key: {report}");
    let (status, report, _) = call(&fx, "POST", "/api/v1/accounts/sync", Some(&fx.key), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["created"], 2);
    let users = fx.state.library.users().unwrap();
    assert!(users.iter().any(|u| u.name == "amy" && u.role == hyrust_core::Role::Admin));
    // the identity settings are the owner's alone, and hide the secret
    let (status, _, _) = call(&fx, "GET", "/api/v1/accounts/identity", Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "an admin key is not the owner");
}

/// A stand-in OpenID Connect provider: discovery and a token endpoint that
/// answers any code with an ID token whose nonce is the code (the test
/// passes the nonce as the code).
async fn fake_provider() -> String {
    use axum::routing::{get, post};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap());
    let iss = issuer.clone();
    let app = axum::Router::new()
        .route(
            "/.well-known/openid-configuration",
            get({
                let iss = iss.clone();
                move || async move {
                    axum::Json(serde_json::json!({
                        "issuer": iss,
                        "authorization_endpoint": format!("{iss}/authorize"),
                        "token_endpoint": format!("{iss}/token"),
                    }))
                }
            }),
        )
        .route(
            "/token",
            post({
                let iss = iss.clone();
                move |body: String| async move {
                    let form: std::collections::HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
                    assert_eq!(form.get("grant_type").map(String::as_str), Some("authorization_code"));
                    assert!(form.get("code_verifier").is_some_and(|v| v.len() >= 43), "PKCE verifier sent");
                    assert_eq!(form.get("client_secret").map(String::as_str), Some("s3cret"));
                    let claims = serde_json::json!({
                        "iss": iss, "aud": "hyrust", "exp": 4_000_000_000u64, "nonce": form["code"],
                        "sub": "subject-1", "preferred_username": "ann", "groups": ["hyrust-mods"],
                    });
                    use base64ct::{Base64UrlUnpadded, Encoding};
                    let jwt = format!("e30.{}.x", Base64UrlUnpadded::encode_string(claims.to_string().as_bytes()));
                    axum::Json(serde_json::json!({ "id_token": jwt, "access_token": "at", "token_type": "Bearer" }))
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    issuer
}

#[tokio::test]
async fn openid_connect_sign_in_end_to_end() {
    let issuer = fake_provider().await;
    let fx = fixture(false);
    let mut id = fx.state.library.identity_settings().unwrap();
    id.oidc.enabled = true;
    id.oidc.issuer = issuer.clone();
    id.oidc.client_id = "hyrust".into();
    id.oidc.client_secret = "s3cret".into();
    id.oidc.public_url = "https://hyrust.example.net".into();
    id.oidc.roles.moderators = vec!["hyrust-mods".into()];
    fx.state.library.set_identity_settings(&owner_actor(), id).unwrap();
    let shown = fx.state.library.identity_settings().unwrap();
    assert!(shown.oidc.client_secret.is_empty() && shown.oidc.has_secret, "the secret is never read back");
    let (_, cfg, _) = call(&fx, "GET", "/api/v1/auth/config", None, None).await;
    assert_eq!(cfg["oidc"]["enabled"], true);

    // start: a redirect to the provider with state, nonce and PKCE
    let (status, _, headers) = call_with(&fx, "GET", "/api/v1/auth/oidc/start?return=/booru", &[], None).await;
    assert!(status.is_redirection(), "{status}");
    let loc = url::Url::parse(headers.get(header::LOCATION).unwrap().to_str().unwrap()).unwrap();
    assert!(loc.as_str().starts_with(&format!("{issuer}/authorize")));
    let q: std::collections::HashMap<String, String> = loc.query_pairs().into_owned().collect();
    assert_eq!(q["redirect_uri"], "https://hyrust.example.net/api/v1/auth/oidc/callback");
    assert_eq!(q["code_challenge_method"], "S256");
    // the provider sends the person back; the code carries the nonce for the fake
    let back = format!("/api/v1/auth/oidc/callback?code={}&state={}", q["nonce"], q["state"]);
    let (status, _, headers) = call_with(&fx, "GET", &back, &[], None).await;
    assert!(status.is_redirection(), "{status}");
    assert_eq!(headers.get(header::LOCATION).unwrap(), "/booru");
    let cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let (_, who, _) = call_with(&fx, "GET", "/api/v1/auth/me", &[("cookie", cookie)], None).await;
    assert_eq!((who["role"].as_str(), who["name"].as_str()), (Some("moderator"), Some("ann")));
    // a state is good once
    let (status, _, _) = call_with(&fx, "GET", &back, &[], None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

async fn booru_call(fx: &Fixture, method: &str, path: &str, headers: &[(&str, String)], body: Option<serde_json::Value>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let req = match body {
        Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = hyrust_api::booru::router(Arc::clone(&fx.state), None).oneshot(req).await.unwrap();
    let status = res.status();
    let h = res.headers().clone();
    (status, h, res.into_body().collect().await.unwrap().to_bytes().to_vec())
}

#[tokio::test]
async fn the_booru_serves_guests_accounts_and_keys() {
    use serde_json::json;
    let fx = fixture(false);
    // guests browse while allowed: the page and the listing
    let (status, _, page) = booru_call(&fx, "GET", "/", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&page).contains("<title>booru</title>"));
    let (status, h, body) = booru_call(&fx, "GET", "/api/post?page=0", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h.get(header::CACHE_CONTROL).unwrap(), "no-store", "listings are never cached");
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["total"], 2);
    let (_, _, me) = booru_call(&fx, "GET", "/auth/me", &[], None).await;
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&me).unwrap()["kind"], "guest");

    // guests off: the page goes to sign-in, the API refuses, sign-in stays open
    let mut s = fx.state.library.account_settings().unwrap();
    s.guest_browse = false;
    fx.state.library.set_account_settings(&owner_actor(), s).unwrap();
    let (status, h, _) = booru_call(&fx, "GET", "/", &[], None).await;
    assert!(status.is_redirection());
    assert_eq!(h.get(header::LOCATION).unwrap(), "/login");
    let (status, _, _) = booru_call(&fx, "GET", "/api/post", &[], None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, login) = booru_call(&fx, "GET", "/login", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&login).contains("sign in"));
    let (status, _, cfg) = booru_call(&fx, "GET", "/auth/config", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&cfg).unwrap()["guest_browse"], false);

    // an account signs in on the booru's own address
    fx.state.library.create_user(&owner_actor(), "viewer", "password1", hyrust_core::Role::User).unwrap();
    let (status, h, _) = booru_call(&fx, "POST", "/auth/login", &[], Some(json!({"name": "viewer", "password": "password1"}))).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = h.get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let signed_in = [("cookie", cookie.clone())];
    let (status, _, _) = booru_call(&fx, "GET", "/api/post", &signed_in, None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = booru_call(&fx, "GET", "/", &signed_in, None).await;
    assert_eq!(status, StatusCode::OK);
    // the booru does not manage accounts
    let (status, _, _) = booru_call(&fx, "GET", "/users", &signed_in, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // signing out from the link ends the session
    let (status, h, _) = booru_call(&fx, "GET", "/logout", &signed_in, None).await;
    assert!(status.is_redirection());
    assert!(h.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("Max-Age=0"));
    let (status, _, _) = booru_call(&fx, "GET", "/api/post", &signed_in, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // a key still works, for scripts
    let (status, _, _) = booru_call(&fx, "GET", "/api/post", &[("hyrust-access-key", fx.read_only_key.clone())], None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn guests_get_their_own_content_rules() {
    use serde_json::json;
    let fx = fixture(false);
    let rules = json!({"rules": [{"id": 0, "name": "no cats for guests", "tags": ["species:cat"], "scope": {"kind": "guests"}}]});
    let (status, _, _) = call(&fx, "PUT", "/api/v1/content-rules", Some(&fx.key), Some(rules)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, guest, _) = call(&fx, "GET", "/api/v1/hybooru/api/post", None, None).await;
    assert_eq!(guest["total"], 1, "the cat is hidden from guests");
    let (_, keyed, _) = call(&fx, "GET", "/api/v1/hybooru/api/post", Some(&fx.read_only_key), None).await;
    assert_eq!(keyed["total"], 2, "but not from others");
}

#[tokio::test]
async fn discarding_files_leaves_no_trace_so_they_import_again() {
    let fx = fixture(true);
    // File 2 sits in my files; discard works straight from there.
    let (status, _, _) = call(
        &fx,
        "POST",
        "/api/v1/files/discard",
        None,
        Some(serde_json::json!({"ids": [2]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "discard needs confirm");
    let (status, json, _) = call(
        &fx,
        "POST",
        "/api/v1/files/discard",
        None,
        Some(serde_json::json!({"ids": [2], "confirm": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["purged"], serde_json::json!([2]));
    assert!(json["paths_removed"].as_u64().unwrap() >= 1, "{json}");
    let (_, json, _) = call(&fx, "GET", "/api/v1/search", None, None).await;
    assert_eq!(json["total"], 1);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?file_domain=trash", None, None).await;
    assert_eq!(json["total"], 0);

    // The same bytes come back as a new import into the inbox, not as
    // "already present" or "previously deleted".
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/import/upload")
        .body(Body::from(png(640, 480, 7)))
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["result"]["status"], "added");
    assert_eq!(json["result"]["id"], 2, "the file record is reused");
    let (_, json, _) = call(&fx, "GET", "/api/v1/search", None, None).await;
    assert_eq!(json["total"], 2);
    let (_, json, _) = call(&fx, "GET", "/api/v1/search?q=system:inbox", None, None).await;
    assert!(json["ids"].as_array().unwrap().contains(&serde_json::json!(2)), "{json}");
    let (status, _, bytes) = call(&fx, "GET", "/api/v1/files/2/content", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!bytes.is_empty());
}

#[tokio::test]
async fn network_settings_and_cookies_are_stored_and_masked() {
    let fx = fixture(true);
    let (status, json, _) = call(&fx, "GET", "/api/v1/network", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["settings"]["routes"].as_array().unwrap().len(), 0);
    assert!(json["user_agent"].as_str().unwrap().starts_with("Hyrust/"));

    // Routes: a bad proxy scheme is refused, a good one stored and tidied.
    let (status, json, _) = call(
        &fx,
        "PUT",
        "/api/v1/network",
        None,
        Some(serde_json::json!({"routes": [{"name": "jp", "proxy": "ftp://x:1", "domains": []}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    let (status, json, _) = call(
        &fx,
        "PUT",
        "/api/v1/network",
        None,
        Some(serde_json::json!({
            "routes": [{"name": " jp ", "proxy": "socks5h://127.0.0.1:1", "domains": [".Pixiv.net", "pximg.net"], "note": "test"}],
            "default_route": "",
            "flaresolverr_url": "http://127.0.0.1:8191/",
            "headers": [{"domain": "i.pximg.net", "name": "Referer", "value": "https://www.pixiv.net/"}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["routes"][0]["name"], "jp");
    assert_eq!(json["routes"][0]["domains"], serde_json::json!(["pixiv.net", "pximg.net"]));
    assert_eq!(json["flaresolverr_url"], "http://127.0.0.1:8191");
    // The fetcher picked the route up: a job naming it is accepted, an
    // unknown default route is not.
    let (status, json, _) = call(
        &fx,
        "PUT",
        "/api/v1/network",
        None,
        Some(serde_json::json!({"routes": [], "default_route": "jp"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{json}");
    let (_, json, _) = call(&fx, "GET", "/api/v1/network", None, None).await;
    assert_eq!(json["settings"]["routes"][0]["name"], "jp", "the bad update changed nothing");

    // Cookies: stored, listed masked, replaced per domain, deleted.
    let (status, json, _) = call(
        &fx,
        "POST",
        "/api/v1/network/cookies",
        None,
        Some(serde_json::json!({"cookies": [
            {"domain": ".pixiv.net", "name": "PHPSESSID", "value": "secret-value-123", "secure": true, "http_only": true},
            {"domain": "pixiv.net", "name": "other", "value": "x"},
            {"domain": "example.com", "name": "gone", "value": "y", "expires_ms": 1}
        ]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let list = json.as_array().unwrap();
    assert_eq!(list.len(), 2, "expired cookie dropped: {json}");
    assert_eq!(list[0]["domain"], "pixiv.net");
    assert_eq!(list[0]["name"], "PHPSESSID");
    assert!(!list[0]["value"].as_str().unwrap().contains("secret"), "{json}");
    let (_, json, _) = call(&fx, "GET", "/api/v1/network", None, None).await;
    assert_eq!(json["cookies"].as_array().unwrap().len(), 2);
    // A fresh snapshot from the extension replaces the domain's cookies.
    let (_, json, _) = call(
        &fx,
        "POST",
        "/api/v1/network/cookies",
        None,
        Some(serde_json::json!({"replace_domains": true, "cookies": [
            {"domain": "pixiv.net", "name": "PHPSESSID", "value": "new"}
        ]})),
    )
    .await;
    assert_eq!(json.as_array().unwrap().len(), 1, "{json}");
    let (_, json, _) = call(&fx, "DELETE", "/api/v1/network/cookies/pixiv.net", None, None).await;
    assert_eq!(json["affected"], 1);
    let (_, json, _) = call(&fx, "GET", "/api/v1/network", None, None).await;
    assert_eq!(json["cookies"].as_array().unwrap().len(), 0);

    // A read-only key may not see or change any of it.
    let (status, _, _) = call(&fx, "GET", "/api/v1/network", Some(&fx.read_only_key), None).await;
    assert!(status == StatusCode::FORBIDDEN || status == StatusCode::OK, "no-auth fixture");
    let fx = fixture(false);
    let (status, _, _) = call(&fx, "GET", "/api/v1/network", Some(&fx.read_only_key), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(&fx, "GET", "/api/v1/network", Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::OK);
}

/// Siblings collapse a tag onto another and parents add tags, for display
/// and search, while the stored tags stay as given.
#[tokio::test]
async fn siblings_and_parents_apply_to_display_and_search() {
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    // File 1 has species:cat and red. Rule: species:cat -> species:feline, feline -> animal.
    let (s, v, _) = call(
        &fx,
        "PUT",
        "/api/v1/tags/rules?service=my%20tags",
        key,
        Some(serde_json::json!({ "siblings": [["species:cat", "species:feline"]], "parents": [["species:feline", "animal"]] })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["siblings"], serde_json::json!([["species:cat", "species:feline"]]));
    assert_eq!(v["parents"], serde_json::json!([["species:feline", "animal"]]));
    let (_, v, _) = call(&fx, "GET", "/api/v1/tags/rules?service=my%20tags", key, None).await;
    assert_eq!(v["siblings"].as_array().unwrap().len(), 1);

    // Searching the ideal, the parent, or the stored tag all find the file.
    for term in ["species:feline", "animal", "species:cat"] {
        let (s, v, _) = call(&fx, "POST", "/api/v1/search", key, Some(serde_json::json!({ "terms": [term], "ids_only": true }))).await;
        assert_eq!(s, StatusCode::OK, "{term}: {v}");
        assert_eq!(v["ids"], serde_json::json!([1]), "{term}");
    }
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", key, Some(serde_json::json!({ "terms": ["-animal"], "ids_only": true }))).await;
    assert_eq!(v["ids"], serde_json::json!([2]));

    // The detail shows both: stored tags and displayed tags.
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/1", key, None).await;
    let mine = v["tags"].as_array().unwrap().iter().find(|t| t["service_name"] == "my tags").unwrap();
    assert_eq!(mine["tags"], serde_json::json!(["red", "species:cat"]));
    assert_eq!(mine["display"], serde_json::json!(["animal", "red", "species:feline"]));

    // The tag list asks for display tags; the manage dialog for stored ones.
    let (_, v, _) = call(&fx, "POST", "/api/v1/files/tags-summary", key, Some(serde_json::json!({ "ids": [1], "display": true }))).await;
    let names: Vec<&str> = v.as_array().unwrap().iter().map(|t| t["tag"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["animal", "red", "species:feline"]);
    let (_, v, _) = call(&fx, "POST", "/api/v1/files/tags-summary", key, Some(serde_json::json!({ "ids": [1] }))).await;
    let names: Vec<&str> = v.as_array().unwrap().iter().map(|t| t["tag"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["red", "species:cat"]);

    // Autocomplete in display mode offers the ideal, not the sibling.
    let (_, v, _) = call(&fx, "GET", "/api/v1/tags/autocomplete?prefix=species:&display=true", key, None).await;
    let names: Vec<&str> = v.as_array().unwrap().iter().map(|t| t["tag"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["species:feline"]);
    let (_, v, _) = call(&fx, "GET", "/api/v1/tags/autocomplete?prefix=species:", key, None).await;
    let names: Vec<&str> = v.as_array().unwrap().iter().map(|t| t["tag"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["species:cat"]);

    // Clearing the rules restores the plain view.
    let (s, _, _) = call(&fx, "PUT", "/api/v1/tags/rules?service=my%20tags", key, Some(serde_json::json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", key, Some(serde_json::json!({ "terms": ["animal"], "ids_only": true }))).await;
    assert_eq!(v["ids"], serde_json::json!([]));
}

/// Content rules: a user key never sees files carrying a hidden tag (search,
/// summaries, detail, thumbnail, tag list); admins and keys outside the
/// rule's scope see everything; a rule can name specific keys.
#[tokio::test]
async fn content_rules_hide_files_from_users() {
    let fx = fixture(false);
    let admin = Some(fx.key.as_str());
    // File 1: species:cat, red. File 2: something else. A user key and a moderator key.
    let user_key = fx.state.library.create_access_key("friend", &Permission::ALL, hyrust_core::Role::User).unwrap();
    let mod_key = fx.state.library.create_access_key("mod", &Permission::ALL, hyrust_core::Role::Moderator).unwrap();
    let (s, v, _) = call(&fx, "GET", "/api/v1/access-keys", admin, None).await;
    assert_eq!(s, StatusCode::OK);
    let roles: Vec<(&str, &str)> = v.as_array().unwrap().iter().map(|k| (k["name"].as_str().unwrap(), k["role"].as_str().unwrap())).collect();
    assert!(roles.contains(&("friend", "user")) && roles.contains(&("mod", "moderator")), "{roles:?}");

    let (s, v, _) = call(&fx, "PUT", "/api/v1/content-rules", admin, Some(serde_json::json!({ "rules": [{ "id": 0, "name": "no cats", "tags": ["species:cat"], "scope": { "kind": "users" } }] }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["rules"][0]["id"], 1);

    let all_ids = |v: &serde_json::Value| v["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect::<Vec<_>>();
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", admin, Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&1), "admin sees the cat");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&mod_key), Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&1), "a moderator is staff");
    let (s, v, _) = call(&fx, "POST", "/api/v1/search", Some(&user_key), Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(!all_ids(&v).contains(&1), "the user does not: {v}");
    assert_eq!(v["total"].as_u64().unwrap() + 1, {
        let (_, a, _) = call(&fx, "POST", "/api/v1/search", admin, Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
        a["total"].as_u64().unwrap()
    });
    let (s, _, _) = call(&fx, "GET", "/api/v1/files/1", Some(&user_key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = call(&fx, "GET", "/api/v1/files/1/thumbnail", Some(&user_key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = call(&fx, "GET", "/api/v1/files/1", admin, None).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _) = call(&fx, "POST", "/api/v1/files/summaries", Some(&user_key), Some(serde_json::json!({ "ids": [1, 2] }))).await;
    assert_eq!(v.as_array().unwrap().len(), 1);
    let (_, v, _) = call(&fx, "POST", "/api/v1/files/tags-summary", Some(&user_key), Some(serde_json::json!({ "ids": [1, 2] }))).await;
    assert!(v.as_array().unwrap().iter().all(|t| t["tag"] != "species:cat"), "{v}");
    let (_, v, _) = call(&fx, "GET", "/api/v1/tags/autocomplete?prefix=species:", Some(&user_key), None).await;
    assert!(v.as_array().unwrap().iter().all(|t| t["tag"] != "species:cat"), "{v}");
    // Counts leave hidden files out: "red" is only on the cat (file 1), so
    // the admin sees it once and the user is not offered it at all.
    let count = |v: &serde_json::Value| v.as_array().unwrap().iter().find(|t| t["tag"] == "red").map(|t| t["count"].as_u64().unwrap());
    let (_, a, _) = call(&fx, "GET", "/api/v1/tags/autocomplete?prefix=re", admin, None).await;
    let (_, u, _) = call(&fx, "GET", "/api/v1/tags/autocomplete?prefix=re", Some(&user_key), None).await;
    assert_eq!(count(&a), Some(1), "{a}");
    assert_eq!(count(&u), None, "{u}");

    // The event stream never names a hidden file to the user.
    let visible = fx.state.library.visible_subset(&[1, 2], hyrust_core::Role::User, None).unwrap();
    assert_eq!(visible, vec![2]);
    let visible = fx.state.library.visible_subset(&[1, 2], hyrust_core::Role::Admin, None).unwrap();
    assert_eq!(visible, vec![1, 2]);
    let many: Vec<u32> = (1..=40).collect();
    let visible = fx.state.library.visible_subset(&many, hyrust_core::Role::User, None).unwrap();
    assert!(!visible.contains(&1) && visible.contains(&2), "{visible:?}");

    // The hidden set is remembered between requests, and worked out again
    // the moment anything is written: a file that gains the tag is hidden
    // at once, and shown again when it loses it.
    let lib = &fx.state.library;
    let cat = vec!["species:cat".to_string()];
    let first = lib.hidden_files_cached(&cat).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &lib.hidden_files_cached(&cat).unwrap()), "kept while nothing changes");
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/tags", admin, Some(serde_json::json!({ "ids": [2], "add": ["species:cat"] }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&user_key), Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert!(!all_ids(&v).contains(&2), "newly tagged, hidden at once: {v}");
    let (s, _, _) = call(&fx, "GET", "/api/v1/files/2/thumbnail", Some(&user_key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(!std::sync::Arc::ptr_eq(&first, &lib.hidden_files_cached(&cat).unwrap()));
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/tags", admin, Some(serde_json::json!({ "ids": [2], "remove": ["species:cat"] }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&user_key), Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&2) && !all_ids(&v).contains(&1), "{v}");

    // Promote the friend to moderator: the rule no longer applies.
    let prefix: String = user_key.chars().take(8).collect();
    let (s, v, _) = call(&fx, "PUT", &format!("/api/v1/access-keys/{prefix}/role"), admin, Some(serde_json::json!({ "role": "moderator" }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&user_key), Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&1), "promoted: {v}");

    // A rule aimed at one key by prefix hides from that key whatever its role.
    let mod_prefix: String = mod_key.chars().take(8).collect();
    let (s, _, _) = call(&fx, "PUT", "/api/v1/content-rules", admin, Some(serde_json::json!({ "rules": [{ "id": 0, "name": "not for mod", "tags": ["species:cat"], "scope": { "kind": "keys", "prefixes": [mod_prefix] } }] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&mod_key), Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert!(!all_ids(&v).contains(&1), "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&user_key), Some(serde_json::json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&1), "{v}");
    // a key of its own is a bot, whatever it may see
    let (_, v, _) = call(&fx, "GET", "/api/v1/verify", Some(&mod_key), None).await;
    assert_eq!((v["role"].clone(), v["sees"]["level"].clone()), (serde_json::json!("bot"), serde_json::json!("staff")));
}

/// A key of its own has no role: it is a bot, never staff once the library
/// has an owner, and sees what it is set to see. Roles of the library's
/// own making are made, given to accounts and listed.
#[tokio::test]
async fn keys_are_bots_and_roles_are_made_and_given() {
    use serde_json::json;
    let fx = fixture(false);
    let first = fx.key.clone();
    let all_ids = |v: &serde_json::Value| v["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect::<Vec<_>>();
    // no owner yet: the key that sees everything keeps the library
    assert_eq!(call(&fx, "GET", "/api/v1/users", Some(&first), None).await.0, StatusCode::OK);
    let (s, v, _) = call(&fx, "POST", "/api/v1/auth/claim-owner", Some(&first), Some(json!({"name": "boss", "password": "correct horse"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // a key that may do everything and see everything, but for one tag
    let (s, made, _) = call(&fx, "POST", "/api/v1/access-keys", Some(&first), Some(json!({"name": "tagger", "permissions": ["all"], "sees": {"level": "everything", "hide": ["Species:Cat"]}}))).await;
    assert_eq!(s, StatusCode::OK, "{made}");
    let tagger = made["access_key"].as_str().unwrap().to_string();
    let (_, v, _) = call(&fx, "GET", "/api/v1/verify", Some(&tagger), None).await;
    assert_eq!((v["role"].clone(), v["sees"].clone()), (json!("bot"), json!({"level": "everything", "hide": ["species:cat"]})));
    // never staff: no accounts, no roles, no invite keys
    for (method, path) in [("GET", "/api/v1/users"), ("GET", "/api/v1/roles"), ("POST", "/api/v1/invite-keys")] {
        assert_eq!(call(&fx, method, path, Some(&tagger), Some(json!({"name": "eve"}))).await.0, StatusCode::FORBIDDEN, "{method} {path}");
    }
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&tagger), Some(json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&2) && !all_ids(&v).contains(&1), "{v}");
    // the list says what it sees; changing that shows the file
    let prefix: String = tagger.chars().take(8).collect();
    let (_, keys, _) = call(&fx, "GET", "/api/v1/access-keys", Some(&first), None).await;
    let listed = keys.as_array().unwrap().iter().find(|k| k["name"] == "tagger").unwrap().clone();
    assert_eq!(listed["sees"], json!({"level": "everything", "hide": ["species:cat"]}));
    let (s, v, _) = call(&fx, "PUT", &format!("/api/v1/access-keys/{prefix}/sees"), Some(&first), Some(json!({"sees": {"level": "users", "hide": []}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&tagger), Some(json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&1), "{v}");
    let (_, v, _) = call(&fx, "GET", "/api/v1/verify", Some(&tagger), None).await;
    assert_eq!(v["sees"], json!({"level": "users", "hide": []}));

    // a role of the library's own: at a user's rank, may tag, sees less
    let (s, role, _) = call(&fx, "POST", "/api/v1/roles", Some(&first), Some(json!({"name": "helper", "base": "user", "permissions": ["search_for_and_fetch_files", "edit_file_tags"], "pages": ["posts"], "sees": {"level": "users", "hide": ["species:cat"]}}))).await;
    assert_eq!(s, StatusCode::OK, "{role}");
    let rid = role["id"].as_u64().unwrap();
    let (s, ann, _) = call(&fx, "POST", "/api/v1/users", Some(&first), Some(json!({"name": "ann", "password": "correct horse", "role": "moderator"}))).await;
    assert_eq!(s, StatusCode::OK, "{ann}");
    let (s, given, _) = call(&fx, "PUT", &format!("/api/v1/users/{}/custom-role", ann["id"]), Some(&first), Some(json!({"role": rid}))).await;
    assert_eq!((s, given["role"].clone(), given["custom_role"].clone()), (StatusCode::OK, json!("user"), json!(rid)), "{given}");
    let (_, roles, _) = call(&fx, "GET", "/api/v1/roles", Some(&first), None).await;
    assert_eq!((roles["roles"][0]["name"].clone(), roles["may_edit"].clone()), (json!("helper"), json!(true)), "{roles}");
    // signed in, ann may tag and does not see what the role hides
    let (s, session, _) = call(&fx, "POST", "/api/v1/auth/login", None, Some(json!({"name": "ann", "password": "correct horse"}))).await;
    assert_eq!(s, StatusCode::OK, "{session}");
    let token = session["token"].as_str().unwrap().to_string();
    let (_, v, _) = call(&fx, "GET", "/api/v1/verify", Some(&token), None).await;
    assert_eq!(v["role"], "user");
    assert!(v["permissions"].as_array().unwrap().contains(&json!("edit_file_tags")), "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&token), Some(json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&2) && !all_ids(&v).contains(&1), "{v}");
    // taken away: a plain user again
    let (s, v, _) = call(&fx, "PUT", &format!("/api/v1/users/{}/custom-role", ann["id"]), Some(&first), Some(json!({"role": null}))).await;
    assert_eq!((s, v["custom_role"].clone()), (StatusCode::OK, serde_json::Value::Null), "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", Some(&token), Some(json!({ "terms": [], "ids_only": true }))).await;
    assert!(all_ids(&v).contains(&1), "{v}");
}

/// Keys can be copied again, regenerated and given new permissions; the
/// owner's key only by the owner, and keys handed out only by admins.
#[tokio::test]
async fn keys_are_copied_regenerated_and_changed() {
    use serde_json::json;
    let fx = fixture(false);
    let first = fx.key.clone();
    let (s, v, _) = call(&fx, "POST", "/api/v1/auth/claim-owner", Some(&first), Some(json!({"name": "boss", "password": "correct horse"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, made, _) = call(&fx, "POST", "/api/v1/access-keys", Some(&first), Some(json!({"name": "tagger", "permissions": ["search_for_and_fetch_files"], "sees": {"level": "users", "hide": ["secret"]}}))).await;
    let tagger = made["access_key"].as_str().unwrap().to_string();
    let p: String = tagger.chars().take(8).collect();
    // copied again: the same key
    let (s, v, _) = call(&fx, "GET", &format!("/api/v1/access-keys/{p}/reveal"), Some(&first), None).await;
    assert_eq!((s, v["access_key"].as_str()), (StatusCode::OK, Some(tagger.as_str())));
    // new permissions
    let (s, v, _) = call(&fx, "PUT", &format!("/api/v1/access-keys/{p}/permissions"), Some(&first), Some(json!({"permissions": ["search_for_and_fetch_files", "edit_file_tags"]}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v, _) = call(&fx, "GET", "/api/v1/verify", Some(&tagger), None).await;
    assert!(v["permissions"].as_array().unwrap().contains(&json!("edit_file_tags")), "{v}");
    // a rule naming the key, then regenerated: the old key is dead, the new one keeps all of it
    let (s, _, _) = call(&fx, "PUT", "/api/v1/content-rules", Some(&first), Some(json!({ "rules": [{ "id": 0, "name": "not for it", "tags": ["species:cat"], "scope": { "kind": "keys", "prefixes": [p] } }] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v, _) = call(&fx, "POST", &format!("/api/v1/access-keys/{p}/regenerate"), Some(&first), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let renewed = v["access_key"].as_str().unwrap().to_string();
    assert_ne!(renewed, tagger);
    assert_eq!(call(&fx, "GET", "/api/v1/verify", Some(&tagger), None).await.0, StatusCode::UNAUTHORIZED);
    let (_, v, _) = call(&fx, "GET", "/api/v1/verify", Some(&renewed), None).await;
    assert_eq!((v["name"].clone(), v["sees"].clone()), (json!("tagger"), json!({"level": "users", "hide": ["secret"]})), "{v}");
    assert!(v["permissions"].as_array().unwrap().contains(&json!("edit_file_tags")), "{v}");
    let (_, rules, _) = call(&fx, "GET", "/api/v1/content-rules", Some(&first), None).await;
    assert_eq!(rules["rules"][0]["scope"]["prefixes"][0].as_str(), Some(&renewed[..8]), "{rules}");

    // a bot that may manage the library still cannot copy keys or touch the owner's
    let (_, made, _) = call(&fx, "POST", "/api/v1/access-keys", Some(&first), Some(json!({"name": "curator", "permissions": ["all"], "sees": {"level": "everything", "hide": []}}))).await;
    let bot = made["access_key"].as_str().unwrap().to_string();
    let owner_p: String = first.chars().take(8).collect();
    let rp: String = renewed.chars().take(8).collect();
    assert_eq!(call(&fx, "GET", &format!("/api/v1/access-keys/{rp}/reveal"), Some(&bot), None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&fx, "POST", &format!("/api/v1/access-keys/{rp}/regenerate"), Some(&bot), None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&fx, "DELETE", &format!("/api/v1/access-keys/{owner_p}"), Some(&bot), None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&fx, "PUT", &format!("/api/v1/access-keys/{owner_p}/permissions"), Some(&bot), Some(json!({"permissions": []}))).await.0, StatusCode::FORBIDDEN);
    // an admin copies a bot's key, but never the owner's
    let (s, v, _) = call(&fx, "POST", "/api/v1/users", Some(&first), Some(json!({"name": "ann", "password": "correct horse", "role": "admin"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, session, _) = call(&fx, "POST", "/api/v1/auth/login", None, Some(json!({"name": "ann", "password": "correct horse"}))).await;
    let ann = session["token"].as_str().unwrap().to_string();
    assert_eq!(call(&fx, "GET", &format!("/api/v1/access-keys/{rp}/reveal"), Some(&ann), None).await.0, StatusCode::OK);
    assert_eq!(call(&fx, "GET", &format!("/api/v1/access-keys/{owner_p}/reveal"), Some(&ann), None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&fx, "POST", &format!("/api/v1/access-keys/{owner_p}/regenerate"), Some(&ann), None).await.0, StatusCode::FORBIDDEN);
}

/// A tag a rule hides is not suggested even when the library still knows
/// it for a file that is gone (in no file domain), which no rule can hide.
#[tokio::test]
async fn a_hidden_tag_is_not_suggested_on_the_strength_of_files_that_are_gone() {
    let fx = fixture(false);
    let admin = Some(fx.key.as_str());
    let user_key = fx.state.library.create_access_key("friend", &Permission::ALL, hyrust_core::Role::User).unwrap();
    let (s, _, _) = call(&fx, "PUT", "/api/v1/content-rules", admin, Some(serde_json::json!({ "rules": [{ "id": 0, "name": "no cats", "tags": ["species:cat"], "scope": { "kind": "users" } }] }))).await;
    assert_eq!(s, StatusCode::OK);
    call(&fx, "POST", "/api/v1/files/trash", admin, Some(serde_json::json!({ "ids": [1] }))).await;
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/purge", admin, Some(serde_json::json!({ "ids": [1], "confirm": true }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let offered = |v: &serde_json::Value, tag: &str| v.as_array().unwrap().iter().any(|t| t["tag"] == tag);
    // The library still knows the tag for the purged file: the admin is offered it.
    let (_, a, _) = call(&fx, "GET", "/api/v1/tags/autocomplete?prefix=species:", admin, None).await;
    assert!(offered(&a, "species:cat"), "{a}");
    for prefix in ["species:", "re"] {
        let (_, u, _) = call(&fx, "GET", &format!("/api/v1/tags/autocomplete?prefix={prefix}"), Some(&user_key), None).await;
        assert!(!offered(&u, "species:cat") && !offered(&u, "red"), "{u}");
    }
}

/// Notes, urls and ratings of a file can be changed from the native API
/// and show in the detail; a rating must fit its service.
#[tokio::test]
async fn notes_urls_and_ratings_are_editable() {
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    let (s, v, _) = call(&fx, "PUT", "/api/v1/files/1/notes", key, Some(serde_json::json!({ "notes": [{ "name": "source text", "text": "hello" }, { "name": "", "text": "dropped" }] }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["notes"], serde_json::json!([{ "name": "source text", "text": "hello" }]));
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/1/urls", key, Some(serde_json::json!({ "add": ["https://example.test/post/1", "https://example.test/post/2"], "remove": [] }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["urls"].as_array().unwrap().len(), 2);
    let (_, v, _) = call(&fx, "POST", "/api/v1/files/1/urls", key, Some(serde_json::json!({ "add": [], "remove": ["https://example.test/post/1"] }))).await;
    assert_eq!(v["urls"], serde_json::json!(["https://example.test/post/2"]));
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/1/urls", key, Some(serde_json::json!({ "add": ["not a url"] }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");

    // A like service exists in a fresh library? Use whatever rating services there are.
    let (_, services, _) = call(&fx, "GET", "/api/v1/services", key, None).await;
    let like = services.as_array().unwrap().iter().find(|s| s["kind"] == "LocalRatingLike").map(|s| s["name"].as_str().unwrap().to_string());
    if let Some(like) = like {
        let (s, v, _) = call(&fx, "PUT", "/api/v1/files/1/rating", key, Some(serde_json::json!({ "service": like, "value": { "Like": true } }))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["ratings"][0]["value"], serde_json::json!({ "Like": true }));
        let (s, v, _) = call(&fx, "PUT", "/api/v1/files/1/rating", key, Some(serde_json::json!({ "service": like, "value": { "Numerical": 0.5 } }))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
        let (_, v, _) = call(&fx, "PUT", "/api/v1/files/1/rating", key, Some(serde_json::json!({ "service": like, "value": null }))).await;
        assert_eq!(v["ratings"].as_array().unwrap().len(), 0);
    }
    let (s, _, _) = call(&fx, "PUT", "/api/v1/files/1/rating", key, Some(serde_json::json!({ "service": "my tags", "value": { "Like": true } }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = call(&fx, "PUT", "/api/v1/files/999/notes", key, Some(serde_json::json!({ "notes": [] }))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// The duplicate filter: a potential pair can be decided same (king,
/// content merged, other trashed), alternates or not related, and each
/// decision takes it off the list and shows in the file's relationships.
#[tokio::test]
async fn duplicate_filter_decides_pairs() {
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    // Files 1 and 2 of the fixture: hand them in as a pair.
    fx.state.library.add_potential_pair(1, 2).unwrap();
    let (s, v, _) = call(&fx, "GET", "/api/v1/duplicates/pairs", key, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["total"], 1);
    assert_eq!(v["pairs"][0]["a"]["id"], 1);
    let (_, v, _) = call(&fx, "GET", "/api/v1/duplicates/stats", key, None).await;
    assert_eq!(v["pending_pairs"], 1);

    // A pair with a file that is no longer here (trashed) is not waiting, and comes back when the file does.
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/trash", key, Some(serde_json::json!({ "ids": [2] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _) = call(&fx, "GET", "/api/v1/duplicates/pairs", key, None).await;
    assert_eq!(v["total"], 0, "{v}");
    let (_, v, _) = call(&fx, "GET", "/api/v1/duplicates/stats", key, None).await;
    assert_eq!(v["pending_pairs"], 0);
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/restore", key, Some(serde_json::json!({ "ids": [2] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v, _) = call(&fx, "GET", "/api/v1/duplicates/stats", key, None).await;
    assert_eq!(v["pending_pairs"], 1);

    // Not related.
    let (s, v, _) = call(&fx, "POST", "/api/v1/duplicates/decide", key, Some(serde_json::json!({ "a": 1, "b": 2, "decision": "false_positive" }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["pending_pairs"], 0);
    assert_eq!(v["false_positives"], 1);
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/1/relationships", key, None).await;
    assert_eq!(v["false_positives"], serde_json::json!([2]));
    // Offering the same pair again is pointless: it stays settled.
    fx.state.library.add_potential_pair(1, 2).unwrap();
    let (_, v, _) = call(&fx, "GET", "/api/v1/duplicates/pairs", key, None).await;
    assert_eq!(v["total"], 0, "{v}");

    // Same: 2 is the king, 1's tags and urls come along, 1 goes to the trash.
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/1/urls", key, Some(serde_json::json!({ "add": ["https://example.test/post/1"] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v, _) = call(&fx, "POST", "/api/v1/duplicates/decide", key, Some(serde_json::json!({ "a": 1, "b": 2, "decision": "same", "king": 2, "merge_content": true, "delete_other": true }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["duplicate_groups"], 1);
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/2", key, None).await;
    assert!(v["urls"].as_array().unwrap().iter().any(|u| u == "https://example.test/post/1"), "{v}");
    let mine = v["tags"].as_array().unwrap().iter().find(|t| t["service_name"] == "my tags").unwrap();
    assert!(mine["tags"].as_array().unwrap().iter().any(|t| t == "species:cat"), "the cat's tags moved to the king: {mine}");
    assert_eq!(v["duplicate_group"]["king"], 2);
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/1", key, None).await;
    assert!(v["domains"].as_array().unwrap().iter().any(|d| d["service_name"] == "trash"), "{v}");
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/1/relationships", key, None).await;
    assert_eq!((v["king"].as_u64(), v["duplicates"].as_array().unwrap().len()), (Some(2), 1));

    // Alternates between 2 and a third file.
    let third = fx.state.library.import_bytes(png(120, 90, 11), None, &ImportOptions::default()).unwrap().id;
    let (s, v, _) = call(&fx, "POST", "/api/v1/duplicates/decide", key, Some(serde_json::json!({ "a": 2, "b": third, "decision": "alternates" }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["alternate_groups"], 1);
    let (_, v, _) = call(&fx, "GET", &format!("/api/v1/files/{third}/relationships"), key, None).await;
    assert_eq!(v["alternates"], serde_json::json!([2]));

    // A search over the fixture's hashes runs and reports.
    let (s, v, _) = call(&fx, "POST", "/api/v1/duplicates/search", key, Some(serde_json::json!({ "distance": 4 }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["candidates"].is_number());
}

/// Tags added by an MCP client (by its `Hyrust-Client` header) or with
/// `source: "ai"` are shown as AI-applied; removing them forgets that.
#[tokio::test]
async fn ai_applied_tags_are_marked() {
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/1/tags", key, Some(serde_json::json!({ "add": ["by a model"], "source": "ai" }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v, _) = call(&fx, "POST", "/api/v1/files/1/tags", key, Some(serde_json::json!({ "add": ["by a person"] }))).await;
    assert_eq!(v["changes"], 1);
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/1", key, None).await;
    let mine = v["tags"].as_array().unwrap().iter().find(|t| t["service_name"] == "my tags").unwrap();
    assert_eq!(mine["ai"], serde_json::json!(["by a model"]), "{mine}");
    assert!(mine["tags"].as_array().unwrap().iter().any(|t| t == "by a person"));
    let (_, _, _) = call(&fx, "POST", "/api/v1/files/1/tags", key, Some(serde_json::json!({ "remove": ["by a model"] }))).await;
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/1", key, None).await;
    let mine = v["tags"].as_array().unwrap().iter().find(|t| t["service_name"] == "my tags").unwrap();
    assert_eq!(mine["ai"], serde_json::json!([]));
}

/// A batch run keeps the copy the weights favour, merges tags except an
/// AI's when asked, and a dry run changes nothing.
#[tokio::test]
async fn batch_duplicates_follow_the_policy() {
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    // File 2 (640x480) beats file 1 (300x200) on resolution. Give file 1 an AI tag and a hand tag.
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/1/tags", key, Some(serde_json::json!({ "add": ["guessed"], "source": "ai" }))).await;
    assert_eq!(s, StatusCode::OK);
    fx.state.library.add_potential_pair(1, 2).unwrap();
    // Age and AI tags do not count; resolution (5) and size (2) beat hand tags (3): 4 of 12.
    let weights = serde_json::json!({ "resolution": 5, "manual_tags": 3, "organic_tags": 2, "size": 2, "ai_tags": 0, "older": 0 });
    let (s, v, _) = call(&fx, "POST", "/api/v1/duplicates/batch", key, Some(serde_json::json!({ "max_distance": 4, "min_confidence": 0.3, "weights": weights, "dry_run": true }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((v["considered"].as_u64(), v["decided"].as_u64()), (Some(1), Some(1)), "{v}");
    assert_eq!(v["sample"][0]["keep"], 2, "{v}");
    let (_, v, _) = call(&fx, "GET", "/api/v1/duplicates/stats", key, None).await;
    assert_eq!(v["pending_pairs"], 1, "a dry run decides nothing");
    // A range that starts past the pair's distance leaves it out.
    let (_, v, _) = call(&fx, "POST", "/api/v1/duplicates/batch", key, Some(serde_json::json!({ "min_distance": 1, "max_distance": 2, "weights": weights, "dry_run": true }))).await;
    assert_eq!((v["decided"].as_u64(), v["skipped_far"].as_u64()), (Some(0), Some(1)), "{v}");
    assert_eq!(v["passes"].as_array().map(Vec::len), Some(2), "one pass per distance: {v}");
    // Too strict a confidence: skipped as unsure.
    let (_, v, _) = call(&fx, "POST", "/api/v1/duplicates/batch", key, Some(serde_json::json!({ "max_distance": 4, "min_confidence": 0.99 }))).await;
    assert_eq!((v["decided"].as_u64(), v["skipped_unsure"].as_u64()), (Some(0), Some(1)), "{v}");
    // For real: merge non-AI tags and urls, trash the loser.
    let (s, v, _) = call(&fx, "POST", "/api/v1/duplicates/batch", key, Some(serde_json::json!({ "max_distance": 4, "min_confidence": 0.3, "weights": weights, "merge_tags": "non_ai", "delete_other": true }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["decided"], 1);
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/2", key, None).await;
    let mine = v["tags"].as_array().unwrap().iter().find(|t| t["service_name"] == "my tags").unwrap();
    let tags = mine["tags"].as_array().unwrap();
    assert!(tags.iter().any(|t| t == "species:cat"), "hand tags came along: {tags:?}");
    assert!(!tags.iter().any(|t| t == "guessed"), "the AI tag did not: {tags:?}");
    assert_eq!(v["duplicate_group"]["king"], 2);
    let (_, v, _) = call(&fx, "GET", "/api/v1/files/1", key, None).await;
    assert!(v["domains"].as_array().unwrap().iter().any(|d| d["service_name"] == "trash"));
}

/// A notice is an event every app receives, named for its key, with the
/// markup passed through untouched.
#[tokio::test]
async fn notices_reach_the_event_stream() {
    let fx = fixture(false);
    let mut rx = fx.state.library.subscribe();
    let (s, v, _) = call(
        &fx,
        "POST",
        "/api/v1/notices",
        Some(&fx.key),
        Some(serde_json::json!({ "kind": "success", "title": "tagging <good>done</good>", "body": "<good>41 new</good>, <warn>63 skipped</warn>", "ttl_ms": 0 })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["kind"], "success");
    assert_eq!(v["source"], "test", "no client header: the key's name");
    let ev = rx.recv().await.unwrap();
    let hyrust_api_types::Change::Notice { notice } = ev.change else { panic!("{:?}", ev.change) };
    assert_eq!(notice.title, "tagging <good>done</good>");
    assert_eq!(notice.body.as_deref(), Some("<good>41 new</good>, <warn>63 skipped</warn>"));
    assert_eq!(notice.ttl_ms, Some(0));
    assert_eq!(notice.id, v["id"].as_u64().unwrap());
    // It is kept, unread; reading and dismissing go through the API.
    let (_, list, _) = call(&fx, "GET", "/api/v1/notices", Some(&fx.key), None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["read"], false);
    let (_, r, _) = call(&fx, "POST", "/api/v1/notices/read", Some(&fx.key), Some(serde_json::json!({ "all": true }))).await;
    assert_eq!(r["affected"], 1);
    let ev = rx.recv().await.unwrap();
    assert_eq!(ev.change, hyrust_api_types::Change::NoticesChanged);
    let (_, list, _) = call(&fx, "GET", "/api/v1/notices", Some(&fx.key), None).await;
    assert_eq!(list[0]["read"], true);
    let (_, d, _) = call(&fx, "DELETE", &format!("/api/v1/notices/{}", notice.id), Some(&fx.key), None).await;
    assert_eq!(d["deleted"], true);
    let (_, list, _) = call(&fx, "GET", "/api/v1/notices", Some(&fx.key), None).await;
    assert!(list.as_array().unwrap().is_empty());
    // Nothing without a title, and not without the popups permission.
    let (s, _, _) = call(&fx, "POST", "/api/v1/notices", Some(&fx.key), Some(serde_json::json!({ "title": "  " }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = call(&fx, "POST", "/api/v1/notices", Some(&fx.read_only_key), Some(serde_json::json!({ "title": "x" }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_booru_serves_vendored_blockly_gzipped() {
    use std::io::Read;
    let fx = fixture(false);
    // open to anyone, even with guests kept out: it is only library code
    let lib = Arc::clone(&fx.state.library);
    let mut s = lib.account_settings().unwrap();
    s.guest_browse = false;
    lib.set_account_settings(&hyrust_library::accounts::Actor::local(), s).unwrap();
    let path = "/vendor/blockly-13.5.0/blockly_compressed.js";
    let file = include_bytes!("../../../apps/booru/vendor/blockly-13.5.0/blockly_compressed.js");
    let (status, h, body) = booru_call(&fx, "GET", path, &[("accept-encoding", "br, gzip;q=0.8".into())], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h[header::CONTENT_ENCODING], "gzip");
    assert!(h[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"));
    assert!(body.len() < file.len() / 3, "gzipped: {} of {}", body.len(), file.len());
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(&body[..]).read_to_end(&mut plain).unwrap();
    assert_eq!(plain, file);
    // without gzip, as it is; pictures are never gzipped
    let (_, h, body) = booru_call(&fx, "GET", path, &[], None).await;
    assert!(h.get(header::CONTENT_ENCODING).is_none());
    assert_eq!(body, file);
    let (status, h, _) = booru_call(&fx, "GET", "/vendor/blockly-13.5.0/media/quote0.png", &[("accept-encoding", "gzip".into())], None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(h.get(header::CONTENT_ENCODING).is_none());
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    // nothing else is served from there
    for p in ["/vendor/blockly-13.5.0/media/click.mp3", "/vendor/../index.html", "/vendor/blockly-13.5.0/../../Cargo.toml"] {
        assert_eq!(booru_call(&fx, "GET", p, &[], None).await.0, StatusCode::NOT_FOUND, "{p}");
    }
}

#[tokio::test]
async fn the_booru_hears_of_retagged_posts_and_nothing_else() {
    use http_body_util::BodyExt;
    let fx = fixture(false);
    let req = Request::builder().uri("/api/events").body(Body::empty()).unwrap();
    let res = hyrust_api::booru::router(Arc::clone(&fx.state), None).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK, "guests may listen while they may browse");
    let mut body = res.into_body();
    let mut seen = String::new();
    let mut next = async |seen: &mut String| {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame()).await.expect("an event").unwrap().unwrap();
        seen.push_str(&String::from_utf8_lossy(&frame.into_data().unwrap()));
    };
    next(&mut seen).await;
    assert!(seen.contains("event: hello"), "{seen}");
    // a notice is the management app's business; a retag is the booru's
    fx.state.library.add_notice(hyrust_api_types::NoticeInfo { title: "private".into(), ..Default::default() }, None).unwrap();
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/1/tags", Some(&fx.key), Some(serde_json::json!({ "add": ["blue"] }))).await;
    assert!(s.is_success());
    while !seen.contains("event: files_changed") {
        next(&mut seen).await;
    }
    assert!(!seen.contains("private") && !seen.contains("event: notice"), "{seen}");
    assert!(seen.contains("\"ids\":[1]") && seen.contains("\"field\":\"tags\""), "{seen}");
}

#[tokio::test]
async fn stream_mode_lists_are_matched_in_one_request() {
    use serde_json::json;
    // file 1 is tagged species:cat and red, file 2 has no tags
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    let m = async |lines: serde_json::Value| {
        let (s, v, _) = call(&fx, "POST", "/api/v1/files/match", key, Some(json!({ "lines": lines }))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["ids"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(m(json!(["red"])).await, vec![1]);
    assert_eq!(m(json!(["-red"])).await, vec![2], "every file but red ones");
    assert_eq!(m(json!(["( red species:cat )"])).await, vec![1]);
    assert_eq!(m(json!(["( red nothing_like_this )"])).await, Vec::<u64>::new());
    assert_eq!(m(json!(["nothing_like_this", "red"])).await, vec![1], "an unknown tag spoils nothing");
    assert_eq!(m(json!(["cat*"])).await, vec![1], "wildcards, words of namespaced tags too");
    assert_eq!(m(json!([])).await, Vec::<u64>::new());
    // trashed files still count (stream mode covers the trash)
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/trash", key, Some(json!({ "ids": [1] }))).await;
    assert!(s.is_success());
    assert_eq!(m(json!(["red"])).await, vec![1]);
}

#[tokio::test]
async fn text_is_gzipped_and_pictures_and_events_are_not() {
    let fx = fixture(true);
    let web = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(web.path().join("assets")).unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html><title>x</title>").unwrap();
    std::fs::write(web.path().join("assets/app.js"), "console.log('hello');\n".repeat(400)).unwrap();
    std::fs::write(web.path().join("assets/pic.png"), png(300, 200, 3)).unwrap();
    let app = hyrust_api::router_with_web(Arc::clone(&fx.state), Some(web.path().to_path_buf()));
    let get = async |path: &str| {
        let req = Request::builder().uri(path).header(header::ACCEPT_ENCODING, "gzip, br").body(Body::empty()).unwrap();
        app.clone().oneshot(req).await.unwrap()
    };
    let js = get("/assets/app.js").await;
    assert_eq!(js.headers().get(header::CONTENT_ENCODING).map(|v| v.to_str().unwrap()), Some("gzip"));
    let png = get("/assets/pic.png").await;
    assert!(png.headers().get(header::CONTENT_ENCODING).is_none(), "pictures are compressed already");
    let events = get("/api/v1/events").await;
    assert_eq!(events.status(), StatusCode::OK);
    assert!(events.headers().get(header::CONTENT_ENCODING).is_none(), "the event stream flows as written");
}

#[tokio::test]
async fn a_hydrus_database_is_imported_into_a_new_library() {
    let fx = fixture(false);
    let enc = |p: &std::path::Path| url::form_urlencoded::byte_serialize(p.display().to_string().as_bytes()).collect::<String>();
    // A copy of the migration fixture with its (empty) media folder, so
    // nothing is written into the repository.
    let tmp = tempfile::tempdir().unwrap();
    let hydrus = tmp.path().join("Hydrus");
    std::fs::create_dir_all(hydrus.join("client_files")).unwrap();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../hyrust-migrate/tests/fixtures/v1");
    for n in ["client.db", "client.master.db", "client.mappings.db"] {
        std::fs::copy(src.join(n), hydrus.join(n)).unwrap();
    }

    let (status, _, _) = call(&fx, "GET", "/api/v1/setup", Some(&fx.read_only_key), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, json, _) = call(&fx, "GET", "/api/v1/setup", Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["file_count"], 2);
    assert_eq!(json["needs_welcome"], false);
    assert_eq!(json["desktop"], false);

    let (status, json, _) = call(&fx, "GET", &format!("/api/v1/setup/folders?path={}", enc(tmp.path())), Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["folders"][0]["name"], "Hydrus");
    assert_eq!(json["folders"][0]["kind"], "hydrus");

    let (status, json, _) = call(&fx, "GET", &format!("/api/v1/setup/hydrus?path={}", enc(&hydrus)), Some(&fx.key), None).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["files"], 3);
    assert!(json["problem"].is_null(), "{json}");
    assert_eq!(json["beside_root"], hydrus.join("hyrust").display().to_string());

    let root = tmp.path().join("library");
    let body = serde_json::json!({ "db_dir": hydrus.display().to_string(), "root": root.display().to_string() });
    let (status, json, _) = call(&fx, "POST", "/api/v1/setup/import-hydrus", Some(&fx.key), Some(body.clone())).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{json}");
    let mut task = serde_json::Value::Null;
    for _ in 0..200 {
        let (_, json, _) = call(&fx, "GET", "/api/v1/setup", Some(&fx.key), None).await;
        task = json["task"].clone();
        if task["state"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(task["state"], "done", "{task}");
    assert_eq!(task["restarting"], false);
    // Every count matches but the files on disk: the copy's media folder is empty.
    let lines = task["report"].as_array().unwrap();
    assert!(lines.iter().filter(|l| l["what"] != "live files present in client_files").all(|l| l["hydrus"] == l["hyrust"]), "{task}");

    let lib = Library::open(&root).unwrap();
    assert_eq!(lib.store.read().unwrap().file_count().unwrap(), 3);
    assert_eq!(lib.layout().files_root(), hydrus.join("client_files"));
    assert!(lib.config().welcomed);
    drop(lib);

    // The same folder again: it holds a library now.
    let (status, _, _) = call(&fx, "POST", "/api/v1/setup/import-hydrus", Some(&fx.key), Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // The Hydrus folder itself is never made into a library.
    let (status, _, _) = call(&fx, "POST", "/api/v1/setup/open", Some(&fx.key), Some(serde_json::json!({ "root": hydrus.display().to_string() }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // An empty folder becomes a new, empty library.
    let other = tmp.path().join("other");
    let (status, json, _) = call(&fx, "POST", "/api/v1/setup/open", Some(&fx.key), Some(serde_json::json!({ "root": other.display().to_string() }))).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["state"], "done");
    assert!(Library::db_path(&other).is_file());
}

#[tokio::test]
async fn backups_are_made_listed_and_restored() {
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    let enc = |p: &std::path::Path| url::form_urlencoded::byte_serialize(p.display().to_string().as_bytes()).collect::<String>();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backups");

    let (st, _, _) = call(&fx, "GET", "/api/v1/backup", Some(&fx.read_only_key), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, j, _) = call(&fx, "GET", "/api/v1/backup", key, None).await;
    assert_eq!(st, StatusCode::OK, "{j}");
    assert!(j["dir"].is_null() && j["database_size"].as_u64().unwrap() > 0, "{j}");
    let (st, _, _) = call(&fx, "POST", "/api/v1/backup/run", key, None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "no folder yet");

    // Never inside the library.
    let own = fx.state.library.root().display().to_string();
    let (st, _, _) = call(&fx, "PUT", "/api/v1/backup", key, Some(serde_json::json!({ "dir": own, "every_hours": 24, "keep": 3 }))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let body = serde_json::json!({ "dir": dir.display().to_string(), "every_hours": 12, "keep": 3 });
    let (st, j, _) = call(&fx, "PUT", "/api/v1/backup", key, Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{j}");
    assert_eq!((j["every_hours"].as_u64(), j["keep"].as_u64()), (Some(12), Some(3)));
    assert_eq!(j["dir_missing"], false);

    let (st, j, _) = call(&fx, "POST", "/api/v1/backup/run", key, None).await;
    assert_eq!(st, StatusCode::OK, "{j}");
    assert_eq!(j["backups"].as_array().unwrap().len(), 1);
    assert!(j["last_error"].is_null());
    let file = j["backups"][0]["path"].as_str().unwrap().to_string();

    // The folder shows as a backup folder, and lists what it holds.
    let (_, j, _) = call(&fx, "GET", &format!("/api/v1/setup/folders?path={}", enc(tmp.path())), key, None).await;
    assert_eq!(j["folders"][0]["kind"], "backup", "{j}");
    let (st, j, _) = call(&fx, "GET", &format!("/api/v1/setup/backups?path={}", enc(&dir)), key, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(j[0]["path"], file);

    // Restore into a new folder; never over a library.
    let (st, _, _) = call(&fx, "POST", "/api/v1/setup/restore", key, Some(serde_json::json!({ "backup": file, "root": own }))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let root = tmp.path().join("restored");
    let (st, j, _) = call(&fx, "POST", "/api/v1/setup/restore", key, Some(serde_json::json!({ "backup": file, "root": root.display().to_string() }))).await;
    assert_eq!(st, StatusCode::OK, "{j}");
    assert_eq!(j["state"], "done");
    let lib = Library::open(&root).unwrap();
    assert_eq!(lib.store.read().unwrap().file_count().unwrap(), 2);
    assert_eq!(lib.layout().files_root(), fx.state.library.layout().files_root());
}

#[tokio::test]
async fn lost_files_are_downloaded_again_and_unknown_ones_brought_in() {
    use axum::routing::get;
    let fx = fixture(false);
    let key = Some(fx.key.as_str());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            axum::Router::new()
                .route("/right.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], png(300, 200, 3)) }))
                .route("/changed.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], png(300, 200, 9)) })),
        )
        .await
        .unwrap()
    });
    let lib = Arc::clone(&fx.state.library);
    let wait = |id: u64| {
        let fx = &fx;
        async move {
            for _ in 0..200 {
                let (_, j, _) = call(fx, "GET", &format!("/api/v1/jobs/{id}"), Some(&fx.key), None).await;
                if j["state"] != "queued" && j["state"] != "running" {
                    return j;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            panic!("job {id} never finished");
        }
    };

    let (st, j, _) = call(&fx, "POST", "/api/v1/recover/scan", key, None).await;
    assert_eq!(st, StatusCode::OK, "{j}");
    assert_eq!((j["checked"].as_u64(), j["missing"].as_u64(), j["unknown"].as_u64()), (Some(2), Some(0), Some(0)));
    let (st, _, _) = call(&fx, "POST", "/api/v1/recover/missing", key, None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "nothing is lost");

    // Both files go missing. The first is still served at one of its
    // urls; the second's url now serves another picture.
    let mut paths = Vec::new();
    for (id, urls) in [(1u32, vec![format!("http://{addr}/changed.png"), format!("http://{addr}/right.png")]), (2, vec![format!("http://{addr}/changed.png")])] {
        let (st, j, _) = call(&fx, "POST", &format!("/api/v1/files/{id}/urls"), key, Some(serde_json::json!({ "add": urls }))).await;
        assert_eq!(st, StatusCode::OK, "{j}");
        let (hash, mime, _, _) = lib.recover_target(hyrust_core::FileId::new(id)).unwrap().unwrap();
        let p = lib.layout().file_path(&hash, mime);
        std::fs::remove_file(&p).unwrap();
        paths.push(p);
    }
    let (_, j, _) = call(&fx, "POST", "/api/v1/recover/scan", key, None).await;
    assert_eq!((j["missing"].as_u64(), j["missing_with_urls"].as_u64()), (Some(2), Some(2)), "{j}");

    let (st, j, _) = call(&fx, "POST", "/api/v1/recover/missing", key, None).await;
    assert_eq!(st, StatusCode::OK, "{j}");
    assert_eq!((j["kind"].as_str(), j["total"].as_u64()), (Some("recover_files"), Some(2)));
    let job = wait(j["id"].as_u64().unwrap()).await;
    assert_eq!((job["done"].as_u64(), job["failed"].as_u64()), (Some(1), Some(1)), "{job}");
    assert!(paths[0].is_file(), "the file is back");
    assert!(!paths[1].exists(), "other bytes are never kept in a file's place");
    assert_eq!(lib.store.read().unwrap().file_count().unwrap(), 2, "nothing new was imported");

    // A file in the files folder the database has never seen.
    let bytes = png(50, 40, 11);
    // Its name (hash and type) as another library would store it.
    let elsewhere = tempfile::tempdir().unwrap();
    let other = Library::init(elsewhere.path()).unwrap();
    let rec = other.import_bytes(bytes.clone(), None, &ImportOptions::default()).unwrap();
    let (hash, mime, _, _) = other.recover_target(hyrust_core::FileId::new(rec.id)).unwrap().unwrap();
    let stray = lib.layout().file_path(&hash, mime);
    std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
    std::fs::write(&stray, &bytes).unwrap();
    let (_, j, _) = call(&fx, "POST", "/api/v1/recover/scan", key, None).await;
    assert_eq!(j["unknown"], 1, "{j}");
    let (st, j, _) = call(&fx, "POST", "/api/v1/recover/unknown", key, None).await;
    assert_eq!(st, StatusCode::OK, "{j}");
    let job = wait(j["id"].as_u64().unwrap()).await;
    assert_eq!(job["failed"], 0, "{job}");
    assert_eq!(lib.store.read().unwrap().file_count().unwrap(), 3);
    assert!(stray.is_file(), "imported where it lies");
    let (_, j, _) = call(&fx, "POST", "/api/v1/recover/scan", key, None).await;
    assert_eq!(j["unknown"], 0, "{j}");
}

#[tokio::test]
async fn without_sign_in_other_sites_pages_are_refused() {
    let fx = fixture(true);
    let get = |headers: Vec<(&'static str, &'static str)>| {
        let fx = &fx;
        async move {
            let h: Vec<(&str, String)> = headers.into_iter().map(|(k, v)| (k, v.to_string())).collect();
            call_with(fx, "GET", "/api/v1/setup", &h, None).await.0
        }
    };
    assert_eq!(get(vec![]).await, StatusCode::OK, "the app's own requests name no origin");
    assert_eq!(get(vec![("origin", "http://127.0.0.1:5173")]).await, StatusCode::OK);
    assert_eq!(get(vec![("origin", "http://localhost:8787")]).await, StatusCode::OK);
    assert_eq!(get(vec![("origin", "http://[::1]:8787")]).await, StatusCode::OK);
    assert_eq!(get(vec![("origin", "chrome-extension://abcdefgh")]).await, StatusCode::OK);
    // Sent to any name but this computer's own, it is refused unless the
    // owner allowed that origin (--allow-origin): a site whose name was
    // pointed at 127.0.0.1 (DNS rebinding) sends its own name, with or
    // without an Origin.
    assert_eq!(get(vec![("origin", "http://nas.lan:8787"), ("host", "nas.lan:8787")]).await, StatusCode::FORBIDDEN, "another name needs --allow-origin");
    assert_eq!(get(vec![("host", "evil.example:8787")]).await, StatusCode::FORBIDDEN, "rebound, no Origin");
    assert_eq!(get(vec![("origin", "http://evil.example:8787"), ("host", "evil.example:8787")]).await, StatusCode::FORBIDDEN, "rebound");
    assert_eq!(get(vec![("host", "127.0.0.1:8787")]).await, StatusCode::OK);
    assert_eq!(get(vec![("host", "localhost:8787")]).await, StatusCode::OK);
    // a forwarded name is not believed without sign-in
    assert_eq!(get(vec![("origin", "https://hyrust.example"), ("host", "127.0.0.1:8787"), ("x-forwarded-host", "hyrust.example")]).await, StatusCode::FORBIDDEN, "behind a proxy needs --allow-origin");
    assert_eq!(get(vec![("origin", "https://evil.example"), ("host", "127.0.0.1:8787")]).await, StatusCode::FORBIDDEN);
    assert_eq!(get(vec![("origin", "http://localhost.evil.example"), ("host", "127.0.0.1:8787")]).await, StatusCode::FORBIDDEN);
    assert_eq!(get(vec![("origin", "null")]).await, StatusCode::FORBIDDEN);
    // With keys, the key is the proof; origins are not looked at.
    let keyed = fixture(false);
    let (st, _, _) = call_with(&keyed, "GET", "/api/v1/setup", &[("origin", "https://evil.example".into()), ("Hyrust-Access-Key", keyed.key.clone())], None).await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn tagging_rules_keep_a_key_from_tagging_files_from_a_site() {
    let fx = fixture(false);
    let admin = Some(fx.key.as_str());
    let lib = &fx.state.library;
    let tagger = lib.create_access_key("tagger", &[Permission::SearchForAndFetchFiles, Permission::EditFileTags], hyrust_core::Role::User).unwrap();
    let prefix = tagger[..8].to_string();
    lib.add_file_urls(hyrust_core::FileId::new(1), &["https://static1.e621.net/data/one.png".into()]).unwrap();

    // Only someone who manages the database sets rules; the tagger reads its own.
    let rules = serde_json::json!({ "rules": [{ "id": 0, "name": "not e621", "sites": ["https://e621.net/posts"], "tags": [], "scope": { "kind": "keys", "prefixes": [prefix] } }] });
    let (s, _, _) = call(&fx, "PUT", "/api/v1/tagging-rules", Some(&tagger), Some(rules.clone())).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v, _) = call(&fx, "PUT", "/api/v1/tagging-rules", admin, Some(rules)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["rules"][0]["sites"][0], "e621.net");
    let (s, v, _) = call(&fx, "GET", "/api/v1/tagging-rules/mine", Some(&tagger), None).await;
    assert_eq!((s, v["rules"].as_array().unwrap().len()), (StatusCode::OK, 1));
    let (_, v, _) = call(&fx, "GET", "/api/v1/tagging-rules/mine", admin, None).await;
    assert_eq!(v["rules"].as_array().unwrap().len(), 0);

    // One file: refused. Many: the held one is skipped, the rest tagged.
    let edit = serde_json::json!({ "add": ["by the tagger"] });
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/1/tags", Some(&tagger), Some(edit.clone())).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/tags", Some(&tagger), Some(serde_json::json!({ "ids": [1, 2], "add": ["by the tagger"] }))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((v["changes"].as_u64(), v["skipped"].as_u64(), v["skipped_by"][0].as_str()), (Some(1), Some(1), Some("not e621")));
    let (_, v, _) = call(&fx, "POST", "/api/v1/search", admin, Some(serde_json::json!({ "terms": ["by the tagger"] }))).await;
    assert_eq!(v["ids"], serde_json::json!([2]), "{v}");
    // The owner still tags it.
    let (s, v, _) = call(&fx, "POST", "/api/v1/files/1/tags", admin, Some(edit)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn without_sign_in_the_one_person_keeps_a_picture_a_name_and_favourites() {
    use serde_json::{Value, json};
    let fx = fixture(true);
    async fn go(fx: &Fixture, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (status, _, bytes) = booru_call(fx, method, path, &[], body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
    let (_, me) = go(&fx, "GET", "/api/me", None).await;
    assert_eq!((me["user"]["id"].clone(), me["user"]["name"].clone(), me["user"]["local"].clone()), (json!(0), json!("local"), json!(true)), "{me}");
    // a name
    assert_eq!(go(&fx, "PUT", "/api/me/name", Some(json!({"name": "x"}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go(&fx, "PUT", "/api/me/name", Some(json!({"name": "Fern"}))).await.1["name"], "Fern");
    assert_eq!(go(&fx, "GET", "/api/me", None).await.1["user"]["name"], "Fern");
    // a favourite, a vote and a collection
    let (_, all) = go(&fx, "GET", "/api/post", None).await;
    let id = all["posts"][0]["id"].as_u64().unwrap();
    assert_eq!(go(&fx, "PUT", &format!("/api/post/{id}/favourite"), None).await.0, StatusCode::OK);
    assert_eq!(go(&fx, "PUT", &format!("/api/post/{id}/vote"), Some(json!({"vote": 1}))).await.0, StatusCode::OK);
    let (_, me) = go(&fx, "GET", "/api/me", None).await;
    assert_eq!((me["favourites"].clone(), me["up"].clone()), (json!([id]), json!([id])));
    assert_eq!(go(&fx, "GET", "/api/post?favourites=true", None).await.1["total"], 1);
    let (status, c) = go(&fx, "POST", "/api/collections", Some(json!({"name": "kept"}))).await;
    assert_eq!((status, c["owner_name"].clone()), (StatusCode::OK, json!("Fern")), "{c}");
    // a collection that begins with a story has that story for its cover
    let (_, _, story) = add_items(&fx);
    let (status, c) = go(&fx, "POST", &format!("/api/collections/{}/files", c["id"]), Some(json!({"add": [story, id]}))).await;
    assert_eq!((status, c["cover"]["item"]["title"].clone(), c["count"].clone()), (StatusCode::OK, json!("Tea at the Edge of Winter"), json!(2)), "{c}");
    // a picture
    let req = Request::builder().method("PUT").uri("/api/me/avatar").body(Body::from(png(32, 32, 5))).unwrap();
    let res = hyrust_api::booru::router(Arc::clone(&fx.state), None).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(booru_call(&fx, "GET", "/api/users/0/avatar", &[], None).await.0, StatusCode::OK);
    let (status, page) = go(&fx, "GET", "/api/users/0", None).await;
    assert_eq!((status, page["name"].clone(), page["is_me"].clone(), page["has_avatar"].clone()), (StatusCode::OK, json!("Fern"), json!(true), json!(true)), "{page}");

    // with sign-in on, nobody is that person and an account's name stays
    let fx = fixture(false);
    fx.state.library.create_user(&owner_actor(), "ann", "password1", hyrust_core::Role::User).unwrap();
    let (status, h, _) = booru_call(&fx, "POST", "/auth/login", &[], Some(json!({"name": "ann", "password": "password1"}))).await;
    assert_eq!(status, StatusCode::OK);
    let ann = [("cookie", h.get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string())];
    assert_eq!(booru_call(&fx, "PUT", "/api/me/name", &ann, Some(json!({"name": "other"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(booru_call(&fx, "GET", "/api/users/0", &ann, None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn accounts_keep_favourites_votes_collections_and_requests_on_the_booru() {
    use serde_json::{Value, json};
    let fx = fixture(false);
    let lib = &fx.state.library;
    let owner = owner_actor();
    lib.create_user(&owner, "ann", "password1", hyrust_core::Role::User).unwrap();
    let bob = lib.create_user(&owner, "bob", "password1", hyrust_core::Role::User).unwrap();
    lib.create_user(&owner, "mod", "password1", hyrust_core::Role::Moderator).unwrap();
    // signing up without a code waits for approval: unverified
    lib.sign_up("newbie", "password1", None).unwrap();
    async fn sign_in(fx: &Fixture, name: &str) -> [(&'static str, String); 1] {
        let (status, h, _) = booru_call(fx, "POST", "/auth/login", &[], Some(json!({"name": name, "password": "password1"}))).await;
        assert_eq!(status, StatusCode::OK);
        [("cookie", h.get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string())]
    }
    async fn go(fx: &Fixture, method: &str, path: &str, who: &[(&str, String)], body: Option<Value>) -> (StatusCode, Value) {
        let (status, _, bytes) = booru_call(fx, method, path, who, body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
    let (ann, as_bob, as_mod, newbie) = (sign_in(&fx, "ann").await, sign_in(&fx, "bob").await, sign_in(&fx, "mod").await, sign_in(&fx, "newbie").await);
    let guest: [(&str, String); 0] = [];

    // who am I: a guest is nobody, an account gets its profile and marks
    assert_eq!(go(&fx, "GET", "/api/me", &guest, None).await.1["user"], Value::Null);
    let (status, me) = go(&fx, "GET", "/api/me", &ann, None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!((me["user"]["name"].clone(), me["approved"].clone(), me["may_decide_requests"].clone()), (json!("ann"), json!(true), json!(false)));
    assert_eq!(go(&fx, "GET", "/api/me", &as_mod, None).await.1["may_decide_requests"], true);

    // the tagged post is 1 (species:cat, red), the bare one 2
    let (_, cat) = go(&fx, "GET", "/api/ids?query=species:cat", &ann, None).await;
    let cat = cat["ids"][0].as_u64().unwrap();
    let (_, all) = go(&fx, "GET", "/api/post", &ann, None).await;
    let other = all["posts"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).find(|i| *i != cat).unwrap();

    // favourites: mine alone, and only posts that exist
    assert_eq!(go(&fx, "PUT", &format!("/api/post/{cat}/favourite"), &guest, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(go(&fx, "PUT", "/api/post/9999/favourite", &ann, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(go(&fx, "PUT", &format!("/api/post/{cat}/favourite"), &ann, None).await.0, StatusCode::OK);
    assert_eq!(go(&fx, "GET", "/api/me", &ann, None).await.1["favourites"], json!([cat]));
    let (_, favs) = go(&fx, "GET", "/api/post?favourites=true", &ann, None).await;
    assert_eq!((favs["total"].clone(), favs["posts"][0]["id"].clone()), (json!(1), json!(cat)));
    assert_eq!(go(&fx, "GET", "/api/post?favourites=true", &as_bob, None).await.1["total"], 0);
    assert_eq!(go(&fx, "GET", "/api/post?favourites=true", &guest, None).await.0, StatusCode::UNAUTHORIZED);

    // votes: approved accounts only, one each, counted on the post
    assert_eq!(go(&fx, "PUT", &format!("/api/post/{cat}/vote"), &newbie, Some(json!({"vote": 1}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(go(&fx, "PUT", &format!("/api/post/{cat}/vote"), &ann, Some(json!({"vote": 1}))).await.1, json!({"up": 1, "down": 0, "vote": 1}));
    assert_eq!(go(&fx, "PUT", &format!("/api/post/{cat}/vote"), &as_bob, Some(json!({"vote": -1}))).await.1["down"], 1);
    let (_, one) = go(&fx, "GET", &format!("/api/post/{cat}"), &guest, None).await;
    assert_eq!((one["up"].clone(), one["down"].clone()), (json!(1), json!(1)));
    let listed = go(&fx, "GET", "/api/post?query=species:cat", &guest, None).await.1;
    assert_eq!(listed["posts"][0]["up"], 1);

    // a blacklist takes posts out of one's own listings; follows make a feed
    let (status, p) = go(&fx, "PATCH", "/api/me/profile", &ann, Some(json!({"blacklist": ["red"], "follows": ["species:cat"], "bio": "hi"}))).await;
    assert_eq!(status, StatusCode::OK, "{p}");
    assert_eq!(go(&fx, "GET", "/api/post", &ann, None).await.1["total"], 1);
    assert_eq!(go(&fx, "GET", "/api/post?blacklist=false", &ann, None).await.1["total"], 2);
    assert_eq!(go(&fx, "GET", "/api/post", &as_bob, None).await.1["total"], 2, "ann's blacklist is ann's");
    assert_eq!(go(&fx, "GET", "/api/post?feed=true&blacklist=false", &ann, None).await.1["posts"][0]["id"], cat);
    assert_eq!(go(&fx, "GET", "/api/post?feed=true", &as_bob, None).await.1["total"], 0, "bob follows nothing");

    // an avatar is a picture, shown as what its bytes are
    let put = |body: Vec<u8>| {
        let req = Request::builder().method("PUT").uri("/api/me/avatar").header("cookie", ann[0].1.clone()).body(Body::from(body)).unwrap();
        hyrust_api::booru::router(Arc::clone(&fx.state), None).oneshot(req)
    };
    assert_eq!(put(b"<script>alert(1)</script>".to_vec()).await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert_eq!(put(png(8, 8, 1)).await.unwrap().status(), StatusCode::OK);
    let ann_id = me["user"]["id"].as_u64().unwrap();
    let (status, h, _) = booru_call(&fx, "GET", &format!("/api/users/{ann_id}/avatar"), &guest, None).await;
    assert_eq!((status, h.get(header::CONTENT_TYPE).unwrap().to_str().unwrap()), (StatusCode::OK, "image/png"));
    assert_eq!(h.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff");

    // collections: private until shown; the unverified cannot publish
    let (status, c) = go(&fx, "POST", "/api/collections", &ann, Some(json!({"name": "cats"}))).await;
    assert_eq!(status, StatusCode::OK, "{c}");
    let cid = c["id"].as_u64().unwrap();
    let (_, c) = go(&fx, "POST", &format!("/api/collections/{cid}/files"), &ann, Some(json!({"add": [other, cat, 9999]}))).await;
    assert_eq!(c["files"], json!([other, cat]), "only posts that exist, in the order added");
    assert_eq!(go(&fx, "GET", &format!("/api/collections/{cid}"), &as_bob, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(go(&fx, "GET", &format!("/api/post?collection={cid}"), &as_bob, None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go(&fx, "POST", &format!("/api/collections/{cid}/files"), &as_bob, Some(json!({"add": [cat]}))).await.0, StatusCode::NOT_FOUND);
    assert_eq!(go(&fx, "POST", "/api/collections", &newbie, Some(json!({"name": "x", "public": true}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(go(&fx, "POST", "/api/collections", &newbie, Some(json!({"name": "x"}))).await.0, StatusCode::OK);
    go(&fx, "PATCH", &format!("/api/collections/{cid}"), &ann, Some(json!({"public": true}))).await;
    let (_, listed) = go(&fx, "GET", &format!("/api/post?collection={cid}"), &guest, None).await;
    assert_eq!(listed["posts"].as_array().unwrap().iter().map(|p| p["id"].clone()).collect::<Vec<_>>(), vec![json!(other), json!(cat)]);
    assert_eq!(go(&fx, "GET", &format!("/api/post?collection={cid}&query=species:cat"), &guest, None).await.1["total"], 1);
    let (_, page) = go(&fx, "GET", &format!("/api/users/{ann_id}"), &as_bob, None).await;
    assert_eq!((page["name"].clone(), page["bio"].clone(), page["collections"][0]["count"].clone(), page["is_me"].clone()), (json!("ann"), json!("hi"), json!(2), json!(false)));
    assert_eq!(page["collections"][0]["cover"]["id"], other);

    // requests: asked by the approved, decided by those the settings name
    assert_eq!(go(&fx, "POST", "/api/requests", &newbie, Some(json!({"site": "e621", "query": "x"}))).await.0, StatusCode::FORBIDDEN);
    let (status, r) = go(&fx, "POST", "/api/requests", &ann, Some(json!({"site": "e621", "query": "some_artist", "note": "please"}))).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let rid = r["id"].as_u64().unwrap();
    assert_eq!(go(&fx, "GET", "/api/requests", &ann, None).await.1.as_array().unwrap().len(), 1);
    assert_eq!(go(&fx, "GET", "/api/requests?all=true", &as_bob, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(go(&fx, "POST", &format!("/api/requests/{rid}/decide"), &as_bob, Some(json!({"accept": true}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(go(&fx, "GET", "/api/requests?all=true", &as_mod, None).await.1[0]["user_name"], "ann");
    let (status, done) = go(&fx, "POST", &format!("/api/requests/{rid}/decide"), &as_mod, Some(json!({"accept": false, "reply": "not that one"}))).await;
    assert_eq!((status, done["status"].clone(), done["decided_by"].clone()), (StatusCode::OK, json!("denied"), json!("mod")));
    // the same routes answer under the main API, where the app decides them
    let (status, all, _) = call(&fx, "GET", "/api/v1/hybooru/api/requests?all=true", Some(fx.key.as_str()), None).await;
    assert_eq!((status, all[0]["status"].clone()), (StatusCode::OK, json!("denied")));

    // removing an account takes what it kept
    lib.delete_user(&owner, bob.id).unwrap();
    assert_eq!(go(&fx, "GET", &format!("/api/post/{cat}"), &guest, None).await.1["down"], 0);
}

/// A forgotten password: the name and the account's recovery code set a new
/// one, end its sessions and use the code up; wrong codes are counted.
#[tokio::test]
async fn a_recovery_code_sets_a_new_password_once() {
    use serde_json::json;
    let fx = fixture(false);
    let lib = &fx.state.library;
    let ann = lib.create_user(&owner_actor(), "ann", "password1", hyrust_core::Role::User).unwrap();
    assert!(!lib.has_recovery_code(ann.id).unwrap());
    assert!(lib.new_recovery_code(ann.id, "not-her-password").is_err(), "the password is asked for");
    let code = lib.new_recovery_code(ann.id, "password1").unwrap();
    assert_eq!(code.len(), 23, "{code}");
    assert!(lib.has_recovery_code(ann.id).unwrap());
    let (session, _) = lib.log_in("ann", "password1").unwrap();

    let recover = |name: &'static str, code: String, password: &'static str| call(&fx, "POST", "/api/v1/auth/recover", None, Some(json!({"name": name, "code": code, "password": password})));
    let (s, v, _) = recover("ann", "AAAAA-AAAAA-AAAAA-AAAAA".into(), "password2").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    let (s, _, _) = recover("nobody", code.clone(), "password2").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v, _) = recover("ann", code.clone(), "short").await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    // typed in lower case without the dashes it is the same code
    let (s, v, _) = recover("Ann", code.replace('-', "").to_lowercase(), "password2").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let next = v["recovery_code"].as_str().unwrap().to_string();
    assert_ne!(next, code);
    assert!(lib.session_user(&session).unwrap().is_none(), "old sessions end");
    assert!(lib.log_in("ann", "password1").is_err());
    assert!(lib.log_in("ann", "password2").is_ok());
    // the used code is gone; the new one works
    let (s, _, _) = recover("ann", code, "password3").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, _) = recover("ann", next, "password3").await;
    assert_eq!(s, StatusCode::OK);
    // guesses are counted like wrong passwords
    for _ in 0..5 {
        recover("ann", "BBBBB-BBBBB-BBBBB-BBBBB".into(), "password4").await;
    }
    let (s, v, _) = recover("ann", "BBBBB-BBBBB-BBBBB-BBBBB".into(), "password4").await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
}

#[tokio::test]
async fn wrong_passwords_make_guessing_wait() {
    use serde_json::json;
    let fx = fixture(false);
    fx.state.library.create_user(&owner_actor(), "ann", "password1", hyrust_core::Role::User).unwrap();
    let login = |name: &'static str, password: &'static str| call(&fx, "POST", "/api/v1/auth/login", None, Some(json!({"name": name, "password": password})));
    for _ in 0..5 {
        assert_eq!(login("ann", "wrong-guess").await.0, StatusCode::UNAUTHORIZED);
    }
    // the sixth try waits, even with the right password
    let (status, body, _) = login("ann", "password1").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(body["error"].as_str().unwrap().contains("try again in"), "{body}");
    // a name nobody has is counted the same way, so the wait tells nothing
    for _ in 0..5 {
        assert_eq!(login("nobody", "wrong-guess").await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(login("nobody", "x").await.0, StatusCode::TOO_MANY_REQUESTS);
    // another account from the same place is not held up
    fx.state.library.create_user(&owner_actor(), "bob", "password1", hyrust_core::Role::User).unwrap();
    assert_eq!(login("bob", "password1").await.0, StatusCode::OK);
    // sign-ups from one place: ten an hour
    for i in 0..10 {
        let (status, out, _) = call(&fx, "POST", "/api/v1/auth/signup", None, Some(json!({"name": format!("new{i}"), "password": "password1"}))).await;
        assert_eq!(status, StatusCode::OK, "{out}");
    }
    let (status, _, _) = call(&fx, "POST", "/api/v1/auth/signup", None, Some(json!({"name": "new10", "password": "password1"}))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn kicks_and_bans_keep_accounts_and_addresses_out() {
    use axum::extract::ConnectInfo;
    use hyrust_api::tls::PeerAddr;
    use serde_json::{Value, json};
    let fx = fixture(false);
    let lib = &fx.state.library;
    let sorrel = lib
        .create_user(
            &owner_actor(),
            "sorrel",
            "password1",
            hyrust_core::Role::User,
        )
        .unwrap();
    let mut s = lib.account_settings().unwrap();
    s.guest_browse = true;
    lib.set_account_settings(&owner_actor(), s).unwrap();

    // a request from an address, to the API or to the booru
    async fn from(
        fx: &Fixture,
        addr: &str,
        booru: bool,
        method: &str,
        path: &str,
        who: Option<(&str, &str)>,
        body: Option<Value>,
    ) -> (StatusCode, Value, String) {
        let mut req = Request::builder().method(method).uri(path);
        if let Some((k, v)) = who {
            req = req.header(k, v);
        }
        let mut req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        req.extensions_mut().insert(ConnectInfo(PeerAddr(
            format!("{addr}:40000").parse().unwrap(),
        )));
        let app = if booru {
            hyrust_api::booru::router(Arc::clone(&fx.state), None)
        } else {
            router(Arc::clone(&fx.state))
        };
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }
    let sign_in = json!({"name": "sorrel", "password": "password1"});
    let (status, out, _) = from(
        &fx,
        "198.51.100.7",
        false,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(sign_in.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let token = out["token"].as_str().unwrap().to_string();
    let bearer = format!("Bearer {token}");
    let me = ("authorization", bearer.as_str());
    let admin = ("hyrust-access-key", fx.key.as_str());
    // signing in noted where from
    let (_, seen, _) = from(
        &fx,
        "203.0.113.1",
        false,
        "GET",
        &format!("/api/v1/users/{}/addresses", sorrel.id),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(seen, json!(["198.51.100.7"]));

    // kicked for an hour: the session is gone, and signing in again says why and for how long
    let kick = json!({"kind": "kick", "user": sorrel.id, "minutes": 60, "reason": "cool off"});
    let (status, block, _) = from(
        &fx,
        "203.0.113.1",
        false,
        "POST",
        "/api/v1/blocks",
        Some(admin),
        Some(kick),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{block}");
    assert_eq!(
        (
            block["kind"].as_str(),
            block["active"].as_bool(),
            block["user_name"].as_str()
        ),
        (Some("kick"), Some(true), Some("sorrel"))
    );
    let (status, _, _) = from(
        &fx,
        "198.51.100.7",
        false,
        "GET",
        "/api/v1/auth/me",
        Some(me),
        None,
    )
    .await;
    assert_ne!(status, StatusCode::OK, "the session ended");
    let (status, out, _) = from(
        &fx,
        "198.51.100.7",
        false,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(sign_in.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        (
            out["blocked"]["kind"].as_str(),
            out["blocked"]["reason"].as_str()
        ),
        (Some("kick"), Some("cool off"))
    );
    assert!(out["blocked"]["until_ms"].as_u64().is_some());
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .starts_with("You have been kicked from this Hyrust for another"),
        "{out}"
    );
    // the wrong password learns nothing of it
    let (status, out, _) = from(
        &fx,
        "198.51.100.7",
        false,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"name": "sorrel", "password": "nope"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(out.get("blocked").is_none());
    // the account alone was kicked: the address still browses as a guest
    let (status, _, _) = from(&fx, "198.51.100.7", true, "GET", "/api/post", None, None).await;
    assert_eq!(status, StatusCode::OK);

    // lifted: back in
    let (status, lifted, _) = from(
        &fx,
        "203.0.113.1",
        false,
        "DELETE",
        &format!("/api/v1/blocks/{}", block["id"]),
        Some(admin),
        None,
    )
    .await;
    assert_eq!(
        (status, lifted["active"].as_bool()),
        (StatusCode::OK, Some(false))
    );
    let (status, out, _) = from(
        &fx,
        "198.51.100.7",
        false,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(sign_in.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let bearer = format!("Bearer {}", out["token"].as_str().unwrap());
    let me = ("authorization", bearer.as_str());

    // banned for good, with the addresses the account came from
    let ban =
        json!({"kind": "ban", "user": sorrel.id, "with_addresses": true, "reason": "<b>spam</b>"});
    let (status, block, _) = from(
        &fx,
        "203.0.113.1",
        false,
        "POST",
        "/api/v1/blocks",
        Some(admin),
        Some(ban),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{block}");
    assert_eq!(block["addresses"], json!(["198.51.100.7"]));
    assert!(block["until_ms"].is_null());
    // from that address nothing answers, signed in or not: the API with what to say...
    for who in [Some(me), None] {
        let (status, out, _) = from(
            &fx,
            "198.51.100.7",
            false,
            "GET",
            "/api/v1/auth/config",
            who,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            out["error"].as_str(),
            Some("You are banned from this Hyrust for good. Reason: <b>spam</b>")
        );
    }
    let (status, out, _) = from(&fx, "198.51.100.7", true, "GET", "/api/post", None, None).await;
    assert_eq!(
        (status, out["blocked"]["kind"].as_str()),
        (StatusCode::FORBIDDEN, Some("ban"))
    );
    // ...and the booru's pages with a page that says it (the reason as text, never as markup)
    let (status, _, page) = from(&fx, "198.51.100.7", true, "GET", "/", None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        page.contains("<h1>Banned</h1>")
            && page.contains("&lt;b&gt;spam&lt;/b&gt;")
            && page.contains("This does not run out."),
        "{page}"
    );
    // other addresses are untouched, and the staff's own key works from anywhere not blocked
    let (status, _, _) = from(&fx, "198.51.100.8", true, "GET", "/api/post", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, list, _) = from(
        &fx,
        "203.0.113.1",
        false,
        "GET",
        "/api/v1/blocks",
        Some(admin),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        list.as_array()
            .unwrap()
            .iter()
            .filter(|b| b["active"] == true)
            .count(),
        1
    );
    // nobody blocks the address they are on
    let own = json!({"kind": "ban", "addresses": ["203.0.113.1"]});
    let (status, _, _) = from(
        &fx,
        "203.0.113.1",
        false,
        "POST",
        "/api/v1/blocks",
        Some(admin),
        Some(own),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // the audit log has it all, and the invite a newcomer came in on
    let mut s = lib.account_settings().unwrap();
    s.signup_invites = true;
    lib.set_account_settings(&owner_actor(), s).unwrap();
    let invite = lib
        .create_invite(&owner_actor(), &Default::default())
        .unwrap();
    let (status, out, _) = from(
        &fx,
        "198.51.100.9",
        false,
        "POST",
        "/api/v1/auth/signup",
        None,
        Some(json!({"name": "tansy", "password": "password1", "invite": invite.code})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let lines: Vec<String> = lib
        .audit(&owner_actor())
        .unwrap()
        .into_iter()
        .map(|a| format!("{} {}", a.actor, a.summary))
        .collect();
    assert!(
        lines.iter().any(|l| *l
            == format!(
                "tansy signed up with the invite code {} (local made it)",
                invite.code
            )),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.ends_with("kicked sorrel for 1 hour: cool off")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.ends_with("lifted the kick on sorrel")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.ends_with("banned sorrel and 1 address for good: <b>spam</b>")),
        "{lines:?}"
    );
    assert_eq!(lib.invites().unwrap()[0].used_by, vec!["tansy".to_string()]);
    // an ordinary account neither sees the list nor adds to it
    let (_, out, _) = from(
        &fx,
        "198.51.100.9",
        false,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"name": "tansy", "password": "password1"})),
    )
    .await;
    let bearer = format!("Bearer {}", out["token"].as_str().unwrap());
    let tansy = ("authorization", bearer.as_str());
    let (status, _, _) = from(
        &fx,
        "198.51.100.9",
        false,
        "GET",
        "/api/v1/blocks",
        Some(tansy),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = from(
        &fx,
        "198.51.100.9",
        false,
        "POST",
        "/api/v1/blocks",
        Some(tansy),
        Some(json!({"kind": "kick", "user": sorrel.id})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn friends_see_the_game_library_as_the_owner_shares_it() {
    use serde_json::{Value, json};
    let fx = fixture(false);
    let lib = &fx.state.library;
    let owner = owner_actor();
    let olive = lib.create_user(&owner, "olive", "password1", hyrust_core::Role::Owner).unwrap().id;
    let ann = lib.create_user(&owner, "ann", "password1", hyrust_core::Role::User).unwrap().id;
    lib.create_user(&owner, "bob", "password1", hyrust_core::Role::User).unwrap();
    async fn sign_in(fx: &Fixture, name: &str) -> [(&'static str, String); 1] {
        let (status, h, _) = booru_call(fx, "POST", "/auth/login", &[], Some(json!({"name": name, "password": "password1"}))).await;
        assert_eq!(status, StatusCode::OK);
        [("cookie", h.get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string())]
    }
    async fn go(fx: &Fixture, method: &str, path: &str, who: &[(&str, String)], body: Option<Value>) -> (StatusCode, Value) {
        let (status, _, bytes) = booru_call(fx, method, path, who, body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
    let (as_olive, as_ann, as_bob) = (sign_in(&fx, "olive").await, sign_in(&fx, "ann").await, sign_in(&fx, "bob").await);
    let game = lib
        .add_game(&hyrust_api_types::GameBody { title: Some("Meadowkeep".into()), notes: Some("my own walkthrough".into()), disliked: Some(true), ..Default::default() }, None)
        .unwrap();

    // a request, found by name, and its answer
    let (status, found) = go(&fx, "GET", "/api/people?like=oli", &as_ann, None).await;
    assert_eq!((status, found[0]["user_id"].as_u64()), (StatusCode::OK, Some(olive as u64)));
    let (_, asked) = go(&fx, "POST", &format!("/api/friends/{olive}"), &as_ann, None).await;
    assert_eq!(asked["friends"], false);
    let (_, waiting) = go(&fx, "GET", "/api/friends", &as_olive, None).await;
    assert_eq!(waiting["incoming"][0]["name"], "ann");
    let (_, asked) = go(&fx, "POST", &format!("/api/friends/{ann}"), &as_olive, None).await;
    assert_eq!(asked["friends"], true);

    // nothing is shared until the owner says
    let (_, seen) = go(&fx, "GET", "/api/games/access", &as_ann, None).await;
    assert_eq!(seen["library"], false);
    assert_eq!(go(&fx, "GET", &format!("/api/games/{}", game.id), &as_ann, None).await.0, StatusCode::FORBIDDEN);
    lib.set_nexus_sharing(hyrust_api_types::NexusSharing {
        library: hyrust_api_types::Audience { friends: true, ..Default::default() },
        bad: hyrust_api_types::Audience { friends: true, ..Default::default() },
        ..Default::default()
    })
    .unwrap();
    let (_, seen) = go(&fx, "GET", "/api/games/access", &as_ann, None).await;
    assert_eq!((seen["library"].as_bool(), seen["rating"].as_bool(), seen["owner"].as_str()), (Some(true), Some(false), Some("olive")));
    let (status, list) = go(&fx, "POST", "/api/games/search", &as_ann, Some(json!({}))).await;
    assert_eq!((status, list["total"].as_u64(), list["games"][0]["bad"].as_bool()), (StatusCode::OK, Some(1), Some(true)));
    assert!(list["games"][0]["rating"].is_null());
    let (status, page) = go(&fx, "GET", &format!("/api/games/{}", game.id), &as_ann, None).await;
    assert_eq!((status, page["title"].as_str()), (StatusCode::OK, Some("Meadowkeep")));
    assert!(!page.to_string().contains("walkthrough") && page.get("archives").is_none() && page.get("notes").is_none());
    assert_eq!(go(&fx, "GET", &format!("/api/games/images/{}-cover-x.png", game.id), &as_ann, None).await.0, StatusCode::NOT_FOUND);
    // a stranger sees nothing
    assert_eq!(go(&fx, "POST", "/api/games/search", &as_bob, Some(json!({}))).await.0, StatusCode::FORBIDDEN);
    // unfriended, ann sees nothing either
    assert_eq!(go(&fx, "DELETE", &format!("/api/friends/{olive}"), &as_ann, None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(go(&fx, "GET", &format!("/api/games/{}", game.id), &as_ann, None).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn accounts_see_who_is_here_and_write_to_each_other() {
    use serde_json::{Value, json};
    let fx = fixture(false);
    let lib = &fx.state.library;
    let owner = owner_actor();
    let ann = lib.create_user(&owner, "ann", "password1", hyrust_core::Role::User).unwrap().id;
    let bob = lib.create_user(&owner, "bob", "password1", hyrust_core::Role::User).unwrap().id;
    lib.sign_up("newbie", "password1", None).unwrap();
    async fn sign_in(fx: &Fixture, name: &str) -> [(&'static str, String); 1] {
        let (status, h, _) = booru_call(fx, "POST", "/auth/login", &[], Some(json!({"name": name, "password": "password1"}))).await;
        assert_eq!(status, StatusCode::OK);
        [("cookie", h.get(header::SET_COOKIE).unwrap().to_str().unwrap().split(';').next().unwrap().to_string())]
    }
    async fn go(fx: &Fixture, method: &str, path: &str, who: &[(&str, String)], body: Option<Value>) -> (StatusCode, Value) {
        let (status, _, bytes) = booru_call(fx, method, path, who, body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
    let (as_ann, as_bob, newbie) = (sign_in(&fx, "ann").await, sign_in(&fx, "bob").await, sign_in(&fx, "newbie").await);
    let guest: [(&str, String); 0] = [];
    let find = |list: &Value, id: u32| list.as_array().unwrap().iter().find(|p| p["user_id"] == id).cloned().unwrap();

    // Experiments start at moderator: a user is refused, by the server too
    assert_eq!(go(&fx, "GET", "/api/presence", &as_ann, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(go(&fx, "GET", "/api/messages", &as_ann, None).await.0, StatusCode::FORBIDDEN);
    // opened to everyone, the routes' own rules are left to say no
    let mut rules = lib.access_rules().unwrap();
    rules.pages.iter_mut().find(|p| p.page == "experiments").unwrap().role = hyrust_core::Role::Guest;
    lib.set_access_rules(&owner, rules.clone()).unwrap();

    // presence: accounts let in only; asking is being seen
    assert_eq!(go(&fx, "GET", "/api/presence", &guest, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(go(&fx, "GET", "/api/presence", &newbie, None).await.0, StatusCode::FORBIDDEN);
    let (status, list) = go(&fx, "GET", "/api/presence", &as_ann, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(find(&list, ann)["status"], "online");
    assert_eq!(find(&list, ann)["choice"], "auto", "one's own choice is told to oneself");
    assert_eq!(find(&list, bob)["status"], "offline", "bob has only signed in");
    assert!(find(&list, bob).get("choice").is_none());
    go(&fx, "GET", "/api/me", &as_bob, None).await;
    assert_eq!(find(&go(&fx, "GET", "/api/presence", &as_ann, None).await.1, bob)["status"], "online");

    // busy with a note; invisible is offline to others, with no last seen
    let (status, me) = go(&fx, "PUT", "/api/me/presence", &as_bob, Some(json!({"choice": "busy", "note": "drawing"}))).await;
    assert_eq!((status, me["status"].clone(), me["note"].clone()), (StatusCode::OK, json!("busy"), json!("drawing")));
    assert_eq!(go(&fx, "PUT", "/api/me/presence", &as_bob, Some(json!({"note": "x".repeat(81)}))).await.0, StatusCode::BAD_REQUEST);
    go(&fx, "PUT", "/api/me/presence", &as_bob, Some(json!({"choice": "invisible"}))).await;
    let seen_by_ann = find(&go(&fx, "GET", "/api/presence", &as_ann, None).await.1, bob);
    assert_eq!((seen_by_ann["status"].clone(), seen_by_ann["last_seen_ms"].clone()), (json!("offline"), Value::Null));
    let own = find(&go(&fx, "GET", "/api/presence", &as_bob, None).await.1, bob);
    assert_eq!((own["status"].clone(), own["choice"].clone()), (json!("online"), json!("invisible")));

    // messages: between accounts let in, never to oneself or nobody
    let to_bob = format!("/api/messages/{bob}");
    assert_eq!(go(&fx, "POST", &to_bob, &guest, Some(json!({"body": "hi"}))).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(go(&fx, "POST", &to_bob, &newbie, Some(json!({"body": "hi"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(go(&fx, "POST", &format!("/api/messages/{ann}"), &as_ann, Some(json!({"body": "me"}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go(&fx, "POST", "/api/messages/9999", &as_ann, Some(json!({"body": "hi"}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(go(&fx, "POST", &to_bob, &as_ann, Some(json!({"body": "   "}))).await.0, StatusCode::BAD_REQUEST);
    let (status, sent) = go(&fx, "POST", &to_bob, &as_ann, Some(json!({"body": "hello bob"}))).await;
    assert_eq!((status, sent["from"].clone(), sent["to"].clone(), sent["read_ms"].clone()), (StatusCode::OK, json!(ann), json!(bob), Value::Null));
    let (_, convos) = go(&fx, "GET", "/api/messages", &as_bob, None).await;
    assert_eq!((convos[0]["with"].clone(), convos[0]["name"].clone(), convos[0]["unread"].clone()), (json!(ann), json!("ann"), json!(1)));
    // reading the thread marks what came as read, for both to see
    let (_, thread) = go(&fx, "GET", &format!("/api/messages/{ann}"), &as_bob, None).await;
    assert_eq!(thread[0]["body"], "hello bob");
    assert!(thread[0]["read_ms"].is_u64());
    assert_eq!(go(&fx, "GET", "/api/messages", &as_bob, None).await.1[0]["unread"], 0);
    assert!(go(&fx, "GET", &to_bob, &as_ann, None).await.1[0]["read_ms"].is_u64());
    // an experiment turned off is refused, however it is asked for
    rules.features.iter_mut().find(|f| f.id == "messages").unwrap().on = false;
    lib.set_access_rules(&owner, rules.clone()).unwrap();
    assert_eq!(go(&fx, "GET", "/api/messages", &as_bob, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(go(&fx, "GET", "/api/presence", &as_bob, None).await.0, StatusCode::OK, "presence is still on");
    rules.features.iter_mut().find(|f| f.id == "messages").unwrap().on = true;
    lib.set_access_rules(&owner, rules).unwrap();
    // a reply joins the same thread
    go(&fx, "POST", &format!("/api/messages/{ann}"), &as_bob, Some(json!({"body": "hi ann"}))).await;
    let (_, thread) = go(&fx, "GET", &to_bob, &as_ann, None).await;
    assert_eq!(thread.as_array().unwrap().iter().map(|m| m["body"].as_str().unwrap()).collect::<Vec<_>>(), ["hello bob", "hi ann"]);
    assert_eq!(go(&fx, "GET", "/api/messages", &newbie, None).await.0, StatusCode::FORBIDDEN);
}

/// A key can belong to an account: the key that claimed ownership is the
/// owner's, and an invite key is its person's. Such a key acts as them.
#[tokio::test]
async fn a_key_that_belongs_to_someone_acts_as_them() {
    use serde_json::json;
    let fx = fixture(false);
    let first = fx.key.clone();
    let as_key = |k: &str| [("hyrust-access-key", k.to_string())];
    // before an owner: the key is its own
    let (_, h, b) = booru_call(&fx, "GET", "/api/me", &as_key(&first), None).await;
    let _ = h;
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&b).unwrap()["user"], serde_json::Value::Null);
    let (status, owner, _) = call(&fx, "POST", "/api/v1/auth/claim-owner", Some(&first), Some(json!({"name": "boss", "password": "correct horse"}))).await;
    assert_eq!(status, StatusCode::OK, "{owner}");
    // now the key is the owner's
    let (_, _, b) = booru_call(&fx, "GET", "/api/me", &as_key(&first), None).await;
    let me: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!((me["user"]["name"].clone(), me["user"]["role"].clone()), (json!("boss"), json!("owner")));
    // an invite key, made by the owner: ann, a moderator
    let (status, inv, _) = call(&fx, "POST", "/api/v1/invite-keys", Some(&first), Some(json!({"name": "ann", "role": "moderator"}))).await;
    assert_eq!(status, StatusCode::OK, "{inv}");
    let ann_key = inv["access_key"].as_str().unwrap().to_string();
    let (_, _, b) = booru_call(&fx, "GET", "/api/me", &as_key(&ann_key), None).await;
    let me: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!((me["user"]["name"].clone(), me["user"]["role"].clone()), (json!("ann"), json!("moderator")));
    // a moderator makes no invite keys
    assert_eq!(call(&fx, "POST", "/api/v1/invite-keys", Some(&ann_key), Some(json!({"name": "eve"}))).await.0, StatusCode::FORBIDDEN);
    // the key list says whose each key is
    let (_, keys, _) = call(&fx, "GET", "/api/v1/access-keys", Some(&first), None).await;
    let accounts: Vec<_> = keys.as_array().unwrap().iter().map(|k| k["account"].clone()).collect();
    assert!(accounts.contains(&json!("boss")) && accounts.contains(&json!("ann")), "{keys}");
}

/// The server's log: admins read and set errors to info; verbose and its
/// lines are the owner's alone. A refused request is logged, with why.
#[tokio::test]
async fn the_verbose_log_is_the_owners_alone() {
    use serde_json::json;
    use std::sync::Mutex;
    struct Fake(Mutex<String>, Mutex<Vec<String>>);
    impl hyrust_api::server_log::LogControl for Fake {
        fn level(&self) -> String {
            self.0.lock().unwrap().clone()
        }
        fn set_level(&self, level: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = level.into();
            Ok(())
        }
        fn lines(&self) -> Vec<String> {
            self.1.lock().unwrap().clone()
        }
    }
    let lines = vec!["2026-12-09T23:12:52Z  INFO hyrustd: open".to_string(), "2026-12-09T23:12:53Z DEBUG hyrust_api::requests: GET /x 200".to_string()];
    hyrust_api::server_log::install(std::sync::Arc::new(Fake(Mutex::new("info".into()), Mutex::new(lines))));
    let fx = fixture(false);
    let first = fx.key.clone();
    call(&fx, "POST", "/api/v1/auth/claim-owner", Some(&first), Some(json!({"name": "boss", "password": "correct horse"}))).await;
    call(&fx, "POST", "/api/v1/users", Some(&first), Some(json!({"name": "ann", "password": "correct horse", "role": "admin"}))).await;
    let (_, session, _) = call(&fx, "POST", "/api/v1/auth/login", None, Some(json!({"name": "ann", "password": "correct horse"}))).await;
    let ann = session["token"].as_str().unwrap().to_string();
    // the admin: no verbose, and no verbose lines
    assert_eq!(call(&fx, "PUT", "/api/v1/server/log/level", Some(&ann), Some(json!({"level": "verbose"}))).await.0, StatusCode::FORBIDDEN);
    let (s, v, _) = call(&fx, "PUT", "/api/v1/server/log/level", Some(&ann), Some(json!({"level": "warnings"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v, _) = call(&fx, "GET", "/api/v1/server/log", Some(&ann), None).await;
    assert_eq!((v["lines"].as_array().unwrap().len(), v["owner"].clone()), (1, json!(false)), "{v}");
    // the owner: all of it
    let (s, v, _) = call(&fx, "PUT", "/api/v1/server/log/level", Some(&first), Some(json!({"level": "verbose"}))).await;
    assert_eq!((s, v["level"].clone(), v["lines"].as_array().unwrap().len()), (StatusCode::OK, json!("verbose"), 2), "{v}");
    assert_eq!(fx.state.library.server_log_level().unwrap().as_deref(), Some("verbose"));
    // while the owner has it at verbose, an admin is told info
    assert_eq!(call(&fx, "GET", "/api/v1/server/log", Some(&ann), None).await.1["level"], json!("info"));
    // a bot never reads it
    let bot = fx.state.library.create_access_key("bot", &Permission::ALL, hyrust_core::Role::Admin).unwrap();
    assert_eq!(call(&fx, "GET", "/api/v1/server/log", Some(&bot), None).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn hidden_files_cannot_be_edited_and_deleted_users_lose_keys() {
    use serde_json::json;
    let fx = fixture(false);
    let first = fx.key.clone();
    call(&fx, "POST", "/api/v1/auth/claim-owner", Some(&first), Some(json!({"name": "boss", "password": "correct horse"}))).await;

    // A user key cannot tag, trash, or discard hidden files, and a bot with
    // ManageDatabase cannot mint new keys or rewrite content rules.
    let user_key = fx.state.library.create_access_key("user", &Permission::ALL, hyrust_core::Role::User).unwrap();
    let (s, _, _) = call(&fx, "POST", "/api/v1/access-keys", Some(&user_key), Some(json!({"name": "escalated", "permissions": ["all"]}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = call(&fx, "PUT", "/api/v1/content-rules", Some(&user_key), Some(json!({ "rules": [] }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (s, _, _) = call(&fx, "PUT", "/api/v1/content-rules", Some(&first), Some(json!({
        "rules": [{ "id": 0, "name": "no cats", "tags": ["species:cat"], "scope": { "kind": "users" } }]
    }))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, cat_search, _) = call(&fx, "POST", "/api/v1/search", Some(&first), Some(json!({ "terms": ["species:cat"] }))).await;
    let cat_id = cat_search["ids"][0].as_u64().unwrap();

    assert_eq!(call(&fx, "POST", &format!("/api/v1/files/{cat_id}/tags"), Some(&user_key), Some(json!({ "remove": ["species:cat"] }))).await.0, StatusCode::NOT_FOUND);
    let (_, batch, _) = call(&fx, "POST", "/api/v1/files/tags", Some(&user_key), Some(json!({ "ids": [cat_id], "remove": ["species:cat"] }))).await;
    assert_eq!(batch["changes"], 0);
    let (_, trashed, _) = call(&fx, "POST", "/api/v1/files/trash", Some(&user_key), Some(json!({ "ids": [cat_id] }))).await;
    assert_eq!(trashed["affected"], 0);

    // Deleting an account revokes its invite key immediately.
    let (s, inv, _) = call(&fx, "POST", "/api/v1/invite-keys", Some(&first), Some(json!({"name": "temp", "role": "user"}))).await;
    assert_eq!(s, StatusCode::OK, "{inv}");
    let inv_uid = inv["user_id"].as_u64().unwrap();
    let inv_key = inv["access_key"].as_str().unwrap().to_string();
    assert_eq!(call(&fx, "GET", "/api/v1/verify", Some(&inv_key), None).await.0, StatusCode::OK);
    assert_eq!(call(&fx, "DELETE", &format!("/api/v1/users/{inv_uid}"), Some(&first), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&fx, "GET", "/api/v1/verify", Some(&inv_key), None).await.0, StatusCode::UNAUTHORIZED);

    // A discarded file keeps its tags for a while: brought back soon, it
    // has them still. Once the upkeep has cleared it, it starts clean.
    let tags_of_2 = |detail: &serde_json::Value| -> Vec<String> {
        detail["tags"].as_array().unwrap().iter().flat_map(|s| s["tags"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(String::from))).collect()
    };
    let reimport = |key: String| {
        let state = Arc::clone(&fx.state);
        async move {
            let req = Request::builder().method("POST").uri("/api/v1/import/upload").header("Hyrust-Access-Key", &key).body(Body::from(png(640, 480, 7))).unwrap();
            assert_eq!(router(state).oneshot(req).await.unwrap().status(), StatusCode::OK);
        }
    };
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/2/tags", Some(&first), Some(json!({ "add": ["kept:tag"] }))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = call(&fx, "POST", "/api/v1/files/discard", Some(&first), Some(json!({ "ids": [2], "confirm": true }))).await;
    assert_eq!(s, StatusCode::OK);
    reimport(first.clone()).await;
    let (_, detail, _) = call(&fx, "GET", "/api/v1/files/2", Some(&first), None).await;
    assert!(tags_of_2(&detail).contains(&"kept:tag".to_string()), "back soon, it keeps its tags: {detail}");
    // back in my files, the upkeep leaves it alone even long after
    assert_eq!(fx.state.library.clean_discarded(u64::MAX).unwrap(), 0);

    let (s, _, _) = call(&fx, "POST", "/api/v1/files/discard", Some(&first), Some(json!({ "ids": [2], "confirm": true }))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(fx.state.library.clean_discarded(u64::MAX).unwrap(), 1, "gone long enough: cleared");
    assert_eq!(fx.state.library.clean_discarded(u64::MAX).unwrap(), 0, "and only once");
    reimport(first.clone()).await;
    let (_, detail, _) = call(&fx, "GET", "/api/v1/files/2", Some(&first), None).await;
    assert!(!tags_of_2(&detail).contains(&"kept:tag".to_string()), "cleared, it starts clean: {detail}");
}

/// The companion extension's page send: it asks which addresses Hyrust
/// reads itself, and a file the browser had to download keeps its address
/// and its page, so it is known by them afterwards.
#[tokio::test]
async fn the_companion_asks_first_and_uploads_keep_their_address() {
    let fx = fixture(true);
    let (status, json, _) = call(
        &fx,
        "POST",
        "/api/v1/import/web/plan",
        None,
        Some(serde_json::json!({"urls": ["https://e621.net/posts/4117611", "https://example.org/gallery/12"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["kinds"], serde_json::json!(["post", null]));

    let url = "https://images.example.org/full/a.png";
    let page = "https://example.org/gallery/12";
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/v1/import/upload?url={}&page={}", urlencoding(url), urlencoding(page)))
        .body(Body::from(png(64, 48, 23)))
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let lib = Arc::clone(&fx.state.library);
    assert_eq!(lib.files_with_url(url).unwrap().len(), 1);
    assert_eq!(lib.files_with_url(page).unwrap().len(), 1);
}

fn urlencoding(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Little-endian 16-bit floats in base64, as the ComfyUI node sends them.
fn f16_base64(values: &[f32]) -> String {
    let bytes: Vec<u8> = values.iter().flat_map(|v| hyrust_library::fingerprints::f16_bits(*v).to_le_bytes()).collect();
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn f16_values(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(2).map(|b| hyrust_library::fingerprints::f32_of(u16::from_le_bytes([b[0], b[1]]))).collect()
}

/// A fingerprint map from search to finished fingerprints: the size floor,
/// tiers by rank, a tier too thin falling back to the tag's average, pass
/// two for the top tag only, and averaging several tags.
#[tokio::test]
async fn a_fingerprint_map_is_built_in_two_passes_and_averaged_by_tag_and_tier() {
    let fx = fixture(true);
    let lib = Arc::clone(&fx.state.library);
    // ten 600 px pictures tagged fp, and fp-even or fp-odd; picture i is
    // scored i and its small vector is [i, 1, 0, -i]
    let mut number = std::collections::HashMap::new();
    for i in 0..10u8 {
        let parity = if i % 2 == 0 { "fp-even" } else { "fp-odd" };
        let opts = ImportOptions { tags: vec!["fp".parse().unwrap(), parity.parse().unwrap()], ..Default::default() };
        let got = lib.import_bytes(png(600, 600, 40 + i), None, &opts).unwrap();
        number.insert(got.id, f32::from(i));
    }
    // one too small for the floor
    let small = ImportOptions { tags: vec!["fp".parse().unwrap()], ..Default::default() };
    lib.import_bytes(png(500, 900, 99), None, &small).unwrap();

    let body = serde_json::json!({
        "name": "test map", "terms": ["fp"], "encoder": "test", "scorer": "test",
        "settings": {"min_short_side": 512, "min_group": 2, "detailed_tags": 1, "high_percent": 20.0, "low_percent": 30.0}
    });
    let (status, json, _) = call(&fx, "POST", "/api/v1/fingerprints", None, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!((json["files"].as_u64(), json["stage"].as_str()), (Some(10), Some("scoring")), "{json}");

    let (_, next, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/next?limit=64", None, None).await;
    assert_eq!(next["stage"], "scoring");
    let files: Vec<u32> = next["files"].as_array().unwrap().iter().map(|f| f["id"].as_u64().unwrap() as u32).collect();
    assert_eq!(files.len(), 10);
    // picture 0 "would not decode"; the rest are scored
    let skipped: Vec<u32> = files.iter().copied().filter(|f| number[f] == 0.0).collect();
    let items: Vec<serde_json::Value> = files
        .iter()
        .filter(|f| number[f] != 0.0)
        .map(|f| {
            let i = number[f];
            serde_json::json!({"id": f, "score": i, "vector": f16_base64(&[i, 1.0, 0.0, -i])})
        })
        .collect();
    let (status, json, _) = call(&fx, "POST", "/api/v1/fingerprints/test%20map/scores", None, Some(serde_json::json!({"items": items, "skipped": skipped}))).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!((json["scored"].as_u64(), json["skipped"].as_u64()), (Some(9), Some(1)), "{json}");

    // pass one is over: nine ranked, two high (9, 8), three low (1, 2, 3);
    // pass two wants the top tag's (fp's) nine pictures
    let (_, next, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/next?limit=64", None, None).await;
    assert_eq!(next["stage"], "detailing", "{next}");
    assert_eq!(next["files"].as_array().unwrap().len(), 9);
    let (_, info, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map", None, None).await;
    assert_eq!((info["high_from"].as_f64(), info["mid_from"].as_f64()), (Some(8.0), Some(4.0)), "{info}");
    assert_eq!((info["tags"].as_u64(), info["detailed_tags"].as_u64()), (Some(3), Some(1)), "{info}");

    let (_, tags, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/tags", None, None).await;
    let even = tags.as_array().unwrap().iter().find(|t| t["tag"] == "fp-even").unwrap();
    // fp-even has 8 high, 4 and 6 mid, 2 low: only mid has two
    assert_eq!((even["count"].as_u64(), even["high"].as_u64(), even["mid"].as_u64(), even["low"].as_u64()), (Some(4), Some(1), Some(2), Some(1)));
    assert_eq!(even["tiers"], serde_json::json!(["mid"]));

    // the small fingerprints are ready before pass two
    let (status, _, bytes) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/embed?tags=fp&tier=high", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f16_values(&bytes), [8.5, 1.0, 0.0, -8.5]);
    // fp-even has no high tier of its own: its average over all, (2+4+6+8)/4;
    // averaged with fp's high, and a tag the map lacks is named
    let req = Request::builder().uri("/api/v1/fingerprints/test%20map/embed?tags=fp,fp-even,nothing&tier=high").body(Body::empty()).unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.headers()["x-shape"], "1,4");
    assert_eq!(res.headers()["x-used"], "high%2Ffp,all%2Ffp-even");
    assert_eq!(res.headers()["x-missing"], "nothing");
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(f16_values(&bytes), [6.75, 1.0, 0.0, -6.75]);
    // rescaled, fp's high average [8.5, 1, 0, -8.5] takes its members'
    // average length: pictures 8 and 9, |[i, 1, 0, -i]| = sqrt(2 i² + 1)
    let (_, _, bytes) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/embed?tags=fp&tier=high&rescale=true", None, None).await;
    let got = f16_values(&bytes);
    let want = (((2.0f32 * 64.0 + 1.0).sqrt() + (2.0f32 * 81.0 + 1.0).sqrt()) / 2.0) / (2.0f32 * 8.5 * 8.5 + 1.0).sqrt();
    for (g, w) in got.iter().zip([8.5 * want, want, 0.0, -8.5 * want]) {
        assert!((g - w).abs() < 0.02, "{got:?}");
    }
    let (status, json, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/embed?tags=fp&kind=detailed", None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no detailed ones yet: {json}");

    // pass two: each picture's detailed vector is 2 × 3 of its number
    for f in next["files"].as_array().unwrap() {
        let id = f["id"].as_u64().unwrap() as u32;
        let values = vec![number[&id]; 6];
        let bytes: Vec<u8> = values.iter().flat_map(|v| hyrust_library::fingerprints::f16_bits(*v).to_le_bytes()).collect();
        let req = Request::builder().method("POST").uri(format!("/api/v1/fingerprints/test%20map/detail/{id}?tokens=2&width=3")).body(Body::from(bytes)).unwrap();
        let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }
    let (_, next, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/next", None, None).await;
    assert_eq!((next["stage"].as_str(), next["left"].as_u64()), (Some("done"), Some(0)), "{next}");
    let req = Request::builder().uri("/api/v1/fingerprints/test%20map/embed?tags=fp&tier=mid&kind=detailed").body(Body::empty()).unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.headers()["x-shape"], "1,2,3");
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(f16_values(&bytes), [5.5; 6], "mid is 4, 5, 6 and 7");
    // the only detailed tag is fp: fp-odd has none
    let (status, _, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/embed?tags=fp-odd&kind=detailed", None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // the negative side: zeros for the small vectors, the blank picture's
    // detailed vectors once the builder has sent them
    let (status, _, bytes) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/uncond?kind=pooled", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f16_values(&bytes), [0.0; 4]);
    let (status, _, _) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/uncond?kind=detailed", None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let blank: Vec<u8> = [0.25f32; 6].iter().flat_map(|v| hyrust_library::fingerprints::f16_bits(*v).to_le_bytes()).collect();
    let req = Request::builder().method("POST").uri("/api/v1/fingerprints/test%20map/uncond?tokens=2&width=3").body(Body::from(blank)).unwrap();
    assert_eq!(router(Arc::clone(&fx.state)).oneshot(req).await.unwrap().status(), StatusCode::NO_CONTENT);
    let req = Request::builder().uri("/api/v1/fingerprints/test%20map/uncond?kind=detailed").body(Body::empty()).unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.headers()["x-shape"], "1,2,3");
    assert_eq!(f16_values(&res.into_body().collect().await.unwrap().to_bytes()), [0.25; 6]);

    // the finished file is a safetensors file anyone can load
    let (status, _, bytes) = call(&fx, "GET", "/api/v1/fingerprints/test%20map/file?kind=detailed", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let n = u64::from_le_bytes(bytes[..8].try_into().unwrap()) as usize;
    let header: serde_json::Value = serde_json::from_slice(&bytes[8..8 + n]).unwrap();
    assert_eq!(header["mid/fp"]["shape"], serde_json::json!([1, 2, 3]));
    assert_eq!(header["__metadata__"]["hyrust_map"], "test map");

    // a read-only key may read maps but not build them
    let locked = fixture(false);
    let (status, _, _) = call(&locked, "GET", "/api/v1/fingerprints", Some(&locked.read_only_key), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(&locked, "POST", "/api/v1/fingerprints", Some(&locked.read_only_key), Some(serde_json::json!({"name": "x", "terms": ["red"]}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(&locked, "POST", "/api/v1/fingerprints", Some(&locked.key), Some(serde_json::json!({"name": "x", "terms": ["red"]}))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(&fx, "DELETE", "/api/v1/fingerprints/test%20map", None, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list, _) = call(&fx, "GET", "/api/v1/fingerprints", None, None).await;
    assert_eq!(list, serde_json::json!([]));
}

#[tokio::test]
async fn nexus_games_are_added_searched_and_hidden_like_files() {
    use serde_json::json;
    let fx = fixture(false);
    // a read-only key sees games but may not add them
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/games", Some(&fx.read_only_key), Some(json!({"title": "Nope"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, a, _) = call(&fx, "POST", "/api/v1/nexus/games", Some(&fx.key), Some(json!({"title": "Alpha", "tags": ["engine:renpy", "source:f95"]}))).await;
    assert_eq!(s, StatusCode::OK, "{a}");
    let (_, b, _) = call(&fx, "POST", "/api/v1/nexus/games", Some(&fx.key), Some(json!({"title": "Beta", "tags": ["engine:unity"]}))).await;
    let (s, list, _) = call(&fx, "POST", "/api/v1/nexus/search", Some(&fx.read_only_key), Some(json!({"terms": ["engine:*"]}))).await;
    assert_eq!(s, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 2);
    assert_eq!(list["games"][0]["title"], "Alpha");
    let (_, tags, _) = call(&fx, "GET", "/api/v1/nexus/tags?like=eng", Some(&fx.key), None).await;
    assert_eq!(tags.as_array().unwrap().len(), 2, "{tags}");
    // an edit, and a cover
    let id = a["id"].as_u64().unwrap();
    let (s, g, _) = call(&fx, "PATCH", &format!("/api/v1/nexus/games/{id}"), Some(&fx.key), Some(json!({"your_version": "1.0", "favourite": true}))).await;
    assert_eq!(s, StatusCode::OK, "{g}");
    assert_eq!(g["favourite"], true);
    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/nexus/games/{id}/cover"))
        .header("Hyrust-Access-Key", &fx.key)
        .body(Body::from(png(8, 12, 5)))
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let g: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let cover = g["cover"].as_str().unwrap().to_string();
    let (s, _, bytes) = call(&fx, "GET", &format!("/api/v1/nexus/images/{cover}"), Some(&fx.read_only_key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(bytes.starts_with(b"\x89PNG"));
    // a key that sees only source:f95 ("which files") sees only Alpha,
    // and not Beta's page or anything of it
    let limited = fx.state.library.create_access_key("limited", &[Permission::SearchForAndFetchFiles], hyrust_core::Role::Admin).unwrap();
    let prefix = &limited[..16];
    let (s, v, _) = call(&fx, "PUT", &format!("/api/v1/access-keys/{prefix}/sees"), Some(&fx.key), Some(json!({"sees": {"level": "everything", "hide": ["-source:f95"]}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, list, _) = call(&fx, "POST", "/api/v1/nexus/search", Some(&limited), Some(json!({}))).await;
    assert_eq!(list["total"], 1, "{list}");
    let beta = b["id"].as_u64().unwrap();
    let (s, _, _) = call(&fx, "GET", &format!("/api/v1/nexus/games/{beta}"), Some(&limited), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // importing reads a path on the server: maintenance only
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/import/gamevault", Some(&fx.read_only_key), Some(json!({"db": "/nowhere"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/import/gamevault", Some(&fx.key), Some(json!({"db": "/nowhere/gamevault.db"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, json, _) = call(&fx, "DELETE", &format!("/api/v1/nexus/games/{beta}"), Some(&fx.key), None).await;
    assert_eq!((s, json["deleted"].as_bool()), (StatusCode::OK, Some(true)));
    // the page of a game deleted as bad is refused, in words an app can tell, until asked again
    let page = "https://example.com/games/delta";
    let (s, added, _) = call(&fx, "POST", "/api/v1/nexus/games/from-url", Some(&fx.key), Some(json!({"url": page}))).await;
    assert_eq!(s, StatusCode::OK);
    let delta = added["game"]["id"].as_u64().unwrap();
    let (s, _, _) = call(&fx, "DELETE", &format!("/api/v1/nexus/games/{delta}?bad=true"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, refused, _) = call(&fx, "POST", "/api/v1/nexus/games/from-url", Some(&fx.key), Some(json!({"url": page}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(refused.to_string().contains(hyrust_api_types::DELETED_GAME), "{refused}");
    // it is listed, and its page is known as a deleted game's
    let (s, list, _) = call(&fx, "GET", "/api/v1/nexus/deleted", Some(&fx.key), None).await;
    assert_eq!((s, list.as_array().map(Vec::len), list[0]["id"].as_u64()), (StatusCode::OK, Some(2), Some(delta)), "Beta and this one, the last deleted first");
    let (s, _, _) = call(&fx, "GET", "/api/v1/nexus/deleted", Some(&fx.read_only_key), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, which, _) = call(&fx, "POST", "/api/v1/nexus/deleted/have", Some(&fx.key), Some(json!([format!("{page}/"), "https://example.com/games/other"]))).await;
    assert_eq!((s, which), (StatusCode::OK, json!([format!("{page}/")])));
    // forgotten: listed no more, and added as any other; then deleted again for what follows
    let (s, gone, _) = call(&fx, "DELETE", &format!("/api/v1/nexus/deleted/{delta}"), Some(&fx.key), None).await;
    assert_eq!((s, gone["deleted"].as_bool()), (StatusCode::OK, Some(true)));
    let (s, plain, _) = call(&fx, "POST", "/api/v1/nexus/games/from-url", Some(&fx.key), Some(json!({"url": page}))).await;
    assert_eq!(s, StatusCode::OK);
    let plain = plain["game"]["id"].as_u64().unwrap();
    let (s, _, _) = call(&fx, "DELETE", &format!("/api/v1/nexus/games/{plain}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    // deleted, not marked bad: its page is not known as a bad game's, and is added as any other
    let (_, which, _) = call(&fx, "POST", "/api/v1/nexus/deleted/have", Some(&fx.key), Some(json!([page]))).await;
    assert_eq!(which, json!([]));
    let (s, again, _) = call(&fx, "POST", "/api/v1/nexus/games/from-url", Some(&fx.key), Some(json!({"url": page}))).await;
    assert_eq!(s, StatusCode::OK, "{again}");
    let plain = again["game"]["id"].as_u64().unwrap();
    let (s, _, _) = call(&fx, "DELETE", &format!("/api/v1/nexus/games/{plain}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    // marked bad afterwards: refused
    let (s, _, _) = call(&fx, "PUT", &format!("/api/v1/nexus/deleted/{plain}"), Some(&fx.read_only_key), Some(json!({"bad": true}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, marked, _) = call(&fx, "PUT", &format!("/api/v1/nexus/deleted/{plain}"), Some(&fx.key), Some(json!({"bad": true}))).await;
    assert_eq!((s, marked["deleted"].as_bool()), (StatusCode::OK, Some(true)));
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/games/from-url", Some(&fx.key), Some(json!({"url": page}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, back, _) = call(&fx, "POST", "/api/v1/nexus/games/from-url", Some(&fx.key), Some(json!({"url": page, "again": true}))).await;
    assert_eq!((s, back["existed"].as_bool()), (StatusCode::OK, Some(false)));
}

#[tokio::test]
async fn nexus_collections_are_made_filled_and_deleted() {
    use serde_json::json;
    let fx = fixture(false);
    let (_, g, _) = call(&fx, "POST", "/api/v1/nexus/games", Some(&fx.key), Some(json!({"title": "Gamma"}))).await;
    let id = g["id"].as_u64().unwrap();
    // made empty: listed for a key that can edit, not for one that only reads; a read-only key cannot make one
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/collections", Some(&fx.read_only_key), Some(json!({"name": "Later"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, list, _) = call(&fx, "POST", "/api/v1/nexus/collections", Some(&fx.key), Some(json!({"name": "Play Later"}))).await;
    assert_eq!((s, &list), (StatusCode::OK, &json!([{"name": "play later", "games": 0}])));
    let (s, list, _) = call(&fx, "GET", "/api/v1/nexus/collections", Some(&fx.read_only_key), None).await;
    assert_eq!((s, list), (StatusCode::OK, json!([])));
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/collections", Some(&fx.key), Some(json!({"name": "a:b"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // a game put in: it has the tag, and the search for it finds it
    let (s, list, _) = call(&fx, "POST", "/api/v1/nexus/collections/games", Some(&fx.key), Some(json!({"name": "play later", "ids": [id], "add": true}))).await;
    assert_eq!((s, &list), (StatusCode::OK, &json!([{"name": "play later", "games": 1}])));
    let (_, found, _) = call(&fx, "POST", "/api/v1/nexus/search", Some(&fx.key), Some(json!({"terms": ["collection:play_later"]}))).await;
    assert_eq!(found["total"], 1, "{found}");
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/collections/games", Some(&fx.read_only_key), Some(json!({"name": "play later", "ids": [id], "add": false}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // deleted: the game stays, without the tag
    let (s, list, _) = call(&fx, "POST", "/api/v1/nexus/collections/remove", Some(&fx.key), Some(json!({"name": "play later"}))).await;
    assert_eq!((s, list), (StatusCode::OK, json!([])));
    let (s, game, _) = call(&fx, "GET", &format!("/api/v1/nexus/games/{id}"), Some(&fx.key), None).await;
    assert_eq!((s, &game["tags"]), (StatusCode::OK, &json!([])));
}

#[tokio::test]
async fn nexus_archives_go_up_and_come_back_and_the_queue_is_controlled() {
    use serde_json::json;
    let fx = fixture(false);
    let (_, g, _) = call(&fx, "POST", "/api/v1/nexus/games", Some(&fx.key), Some(json!({"title": "Gamma"}))).await;
    let id = g["id"].as_u64().unwrap();
    // settings: the key is kept and never sent back; read-only keys cannot set them
    let (s, _, _) = call(&fx, "PUT", "/api/v1/nexus/settings", Some(&fx.read_only_key), Some(json!({"itch_api_key": "x"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v, _) = call(&fx, "PUT", "/api/v1/nexus/settings", Some(&fx.key), Some(json!({"itch_api_key": "itch-secret", "check_every_hours": 24}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((v["itch_api_key"].as_str(), v["itch_key_saved"].as_bool()), (Some(""), Some(true)));
    let (_, v, _) = call(&fx, "GET", "/api/v1/nexus/settings", Some(&fx.read_only_key), None).await;
    assert_eq!(v["library_in_use"], "", "where things are is for those who can change it");
    let (_, p, _) = call(&fx, "GET", &format!("/api/v1/nexus/games/{id}/place"), Some(&fx.read_only_key), None).await;
    assert_eq!(p["library"], "the game library");
    assert!(!v.to_string().contains("itch-secret"));
    // a game with no site cannot be checked
    let (s, _, _) = call(&fx, "POST", "/api/v1/nexus/check", Some(&fx.key), Some(json!({"games": [id]}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // an upload, streamed, and the same bytes back
    // a file that is no archive and no game is not kept
    let junk = Request::builder().method("PUT").uri(format!("/api/v1/nexus/games/{id}/archives?name=notes.zip&kind=release")).header("Hyrust-Access-Key", &fx.key).body(Body::from("just words")).unwrap();
    assert_eq!(router(Arc::clone(&fx.state)).oneshot(junk).await.unwrap().status(), StatusCode::BAD_REQUEST);
    let bytes: Vec<u8> = b"PK\x03\x04".iter().copied().chain((0..199_996u32).map(|i| (i % 251) as u8)).collect();
    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/nexus/games/{id}/archives?name=..%2Fgamma%201.0.zip&version=1.0&kind=release"))
        .header("Hyrust-Access-Key", &fx.key)
        .body(Body::from(bytes.clone()))
        .unwrap();
    let res = router(Arc::clone(&fx.state)).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let g: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let name = g["archives"][0]["name"].as_str().unwrap().to_string();
    assert!(!name.contains('/') && !name.contains(".."), "{name}");
    assert_eq!(g["archives"][0]["size_bytes"], 200_000);
    let (s, _, back) = call(&fx, "GET", &format!("/api/v1/nexus/games/{id}/archives/{}", name.replace(' ', "%20")), Some(&fx.read_only_key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(back[..] == bytes[..]);
    // a download queued (the queue is idle in tests), then cancelled and removed
    let (s, t, _) = call(&fx, "POST", &format!("/api/v1/nexus/games/{id}/download"), Some(&fx.key), Some(json!({"version": "1.0", "url": "https://pixeldrain.com/u/abc"}))).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    assert_eq!(t["link"]["how"], "nas");
    let tid = t["id"].as_u64().unwrap();
    let (_, list, _) = call(&fx, "GET", "/api/v1/nexus/tasks", Some(&fx.read_only_key), None).await;
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    let (s, _, _) = call(&fx, "POST", &format!("/api/v1/nexus/tasks/{tid}/cancel"), Some(&fx.read_only_key), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, t, _) = call(&fx, "POST", &format!("/api/v1/nexus/tasks/{tid}/cancel"), Some(&fx.key), None).await;
    assert_eq!((s, t["state"].as_str()), (StatusCode::OK, Some("cancelled")));
    let (_, d, _) = call(&fx, "DELETE", &format!("/api/v1/nexus/tasks/{tid}"), Some(&fx.key), None).await;
    assert_eq!(d["deleted"], true);
    // install, play, uninstall
    let (s, g, _) = call(&fx, "PUT", &format!("/api/v1/nexus/games/{id}/install"), Some(&fx.key), Some(json!({"install": {"version": "1.0", "folder": "D:/Games/Gamma", "pc": "pc", "saves": [], "at_ms": 1}, "set_your_version": true}))).await;
    assert_eq!(s, StatusCode::OK, "{g}");
    assert_eq!(g["your_version"], "1.0");
    let (_, g, _) = call(&fx, "POST", &format!("/api/v1/nexus/games/{id}/played"), Some(&fx.key), Some(json!({"seconds": 600}))).await;
    assert!(g["play_seconds"].as_u64().unwrap() >= 600, "{g}");
    // no folder in the game library: said so
    let (s, _, _) = call(&fx, "GET", &format!("/api/v1/nexus/games/{id}/folder"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, g, _) = call(&fx, "DELETE", &format!("/api/v1/nexus/games/{id}/archives/{}", name.replace(' ', "%20")), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(g["archives"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn vellum_saves_from_the_extension_and_reads_back_like_nexus() {
    use serde_json::json;
    let fx = fixture(false);
    // what the extension sends (old Vellum's field names)
    let page = json!({
        "site": "ao3",
        "source_url": "https://archiveofourown.org/works/1",
        "title": "Invented",
        "author": "someone",
        "tags": ["\"Slow Burn\"", "dragons"],
        "chapters": [{"ckey": "c1", "idx": 0, "title": "One", "content": "<p>Hello <b>there</b><script>x()</script></p>"}],
    });
    // a read-only key may look but not save
    let (s, _, _) = call(&fx, "POST", "/api/v1/vellum/save", Some(&fx.read_only_key), Some(page.clone())).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, saved, _) = call(&fx, "POST", "/api/v1/vellum/save", Some(&fx.key), Some(page)).await;
    assert_eq!(s, StatusCode::OK, "{saved}");
    let id = saved["id"].as_u64().unwrap();
    let (_, exists, _) = call(&fx, "GET", "/api/v1/vellum/exists?url=https%3A%2F%2Farchiveofourown.org%2Fworks%2F1&ckey=c1", Some(&fx.read_only_key), None).await;
    assert_eq!((exists["exists"].as_bool(), exists["has_chapter"].as_bool()), (Some(true), Some(true)));
    let (s, list, _) = call(&fx, "POST", "/api/v1/vellum/search", Some(&fx.read_only_key), Some(json!({"terms": ["slow burn"]}))).await;
    assert_eq!(s, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 1);
    let (_, read, _) = call(&fx, "GET", &format!("/api/v1/vellum/stories/{id}"), Some(&fx.read_only_key), None).await;
    assert_eq!(read["look"]["theme"], "midnight");
    let chapter = read["story"]["chapters"][0]["id"].as_u64().unwrap();
    let (_, text, _) = call(&fx, "GET", &format!("/api/v1/vellum/stories/{id}/chapters/{chapter}"), Some(&fx.read_only_key), None).await;
    assert_eq!(text["html"], "<p>Hello <strong>there</strong></p>");
    // editing takes the tag permission
    let (s, _, _) = call(&fx, "PATCH", &format!("/api/v1/vellum/stories/{id}"), Some(&fx.read_only_key), Some(json!({"favourite": true}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, edited, _) = call(&fx, "PATCH", &format!("/api/v1/vellum/stories/{id}"), Some(&fx.key), Some(json!({"favourite": true, "add_tags": ["category:keepers"]}))).await;
    assert_eq!(s, StatusCode::OK, "{edited}");
    assert_eq!(edited["favourite"], true);
    let (_, authors, _) = call(&fx, "GET", "/api/v1/vellum/authors", Some(&fx.key), None).await;
    assert_eq!(authors[0]["name"], "someone");
    let (s, _, _) = call(&fx, "DELETE", &format!("/api/v1/vellum/stories/{id}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = call(&fx, "GET", &format!("/api/v1/vellum/stories/{id}"), Some(&fx.key), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// Two invented games and a story in the fixture's library, made at times
/// between its files'.
fn add_items(fx: &Fixture) -> (u32, u32, u32) {
    use hyrust_api_types::{GameBody, StorySave, StorySaveChapter};
    let lib = &fx.state.library;
    let game = |title: &str, tags: &[&str]| {
        let g = lib
            .add_game(&GameBody { title: Some(title.into()), tags: Some(tags.iter().map(|t| t.to_string()).collect()), ..Default::default() }, None)
            .unwrap();
        hyrust_library::booru_items::post_of(hyrust_library::booru_items::ItemKind::Game, g.id).unwrap()
    };
    let a = game("Lighthouse Keeper", &["adventure", "genre:puzzle"]);
    let b = game("Clockwork Orchard", &["species:cat"]);
    let saved = lib
        .save_story(
            &StorySave {
                site: "ao3".into(),
                source_url: "https://archiveofourown.org/works/1".into(),
                title: Some("Tea at the Edge of Winter".into()),
                author: Some("Marrow Quill".into()),
                tags: vec!["adventure".into()],
                chapters: vec![StorySaveChapter { ckey: Some("1".into()), idx: Some(0), title: Some("One".into()), content: Some("<p>Tea.</p>".into()), ..Default::default() }],
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let s = hyrust_library::booru_items::post_of(hyrust_library::booru_items::ItemKind::Story, saved.id).unwrap();
    (a, b, s)
}

#[tokio::test]
async fn the_booru_lists_games_and_stories_when_asked() {
    use serde_json::json;
    let fx = fixture(false);
    let k = Some(fx.read_only_key.as_str());
    let (a, b, s) = add_items(&fx);
    // nothing said: the files alone, as the web page and older apps expect
    let (_, plain, _) = call(&fx, "GET", "/api/v1/hybooru/api/post", k, None).await;
    assert_eq!(plain["total"], 2, "{plain}");
    let (_, all, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?kind=all", k, None).await;
    assert_eq!(all["total"], 5, "{all}");
    let ids: Vec<u64> = all["posts"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 5);
    // newest first: the story came in last
    assert_eq!(ids[0], s as u64, "{all}");
    let story = &all["posts"][0];
    assert_eq!(story["item"]["kind"], "story");
    assert_eq!(story["item"]["by"], "Marrow Quill");
    let (_, games, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?kind=games", k, None).await;
    assert_eq!(games["total"], 2);
    let (_, stories, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?kind=stories", k, None).await;
    assert_eq!(stories["total"], 1);
    let (_, art, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?kind=art", k, None).await;
    assert_eq!(art["total"], 2);
    // their tags answer searches, with the files'
    let (_, cats, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?kind=all&query=species:cat", k, None).await;
    assert_eq!(cats["total"], 2, "the cat file and the cat game: {cats}");
    let (_, adv, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?kind=all&query=adventure%20-genre:puzzle", k, None).await;
    let found: Vec<u64> = adv["posts"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    assert_eq!(found, vec![s as u64], "{adv}");
    // and so do their names and who made them, whole or in part
    let found = |v: &serde_json::Value| v["posts"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect::<Vec<u64>>();
    for (query, want) in [("lighthouse", vec![a]), ("Keeper%20light", vec![a]), ("orchard", vec![b]), ("marrow", vec![s]), ("author:marrow_quill", vec![s]), ("title:tea", vec![s]), ("winter%20adventure", vec![s]), ("title:marrow", vec![]), ("lighthouse%20orchard", vec![]), ("light*", vec![a]), ("*work*", vec![b]), ("author:mar*", vec![s]), ("keep*%20adv*", vec![a]), ("house*", vec![])] {
        let (_, got, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/post?kind=all&query={query}"), k, None).await;
        assert_eq!(found(&got), want.iter().map(|p| *p as u64).collect::<Vec<u64>>(), "{query}: {got}");
    }
    // art alone is searched by tags, as before
    let (_, got, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?query=lighthouse", k, None).await;
    assert_eq!(got["total"], 0, "{got}");
    // a name is no tag: lists of lines (a blacklist, stream mode) do not catch by it
    let (_, by_name, _) = call(&fx, "GET", "/api/v1/hybooru/api/ids?query=lighthouse", k, None).await;
    assert_eq!(by_name["ids"].as_array().map(Vec::len).unwrap_or(0), 0, "{by_name}");
    let (_, ids, _) = call(&fx, "GET", "/api/v1/hybooru/api/ids?query=adventure", k, None).await;
    let ids: Vec<u64> = ids["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(ids, vec![a as u64, s as u64]);
    let (_, done, _) = call(&fx, "GET", "/api/v1/hybooru/api/tags?query=*adv*", k, None).await;
    assert_eq!(done["tags"]["adventure"], 2, "{done}");
    // a post page
    let (status, post, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/post/{a}"), k, None).await;
    assert_eq!(status, StatusCode::OK, "{post}");
    assert_eq!(post["item"]["title"], "Lighthouse Keeper");
    assert_eq!(post["tags"]["adventure"], 2);
    // a story is read where it is posted; a game or a file has no chapters
    let (status, text, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/story/{s}/chapters/0"), k, None).await;
    assert_eq!((status, text["html"].as_str()), (StatusCode::OK, Some("<p>Tea.</p>")), "{text}");
    for gone in [format!("{s}/chapters/1"), format!("{a}/chapters/0"), "1/chapters/0".to_string(), format!("{s}/author-image")] {
        let (status, _, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/story/{gone}"), k, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{gone}");
    }
    // the content rules hide them by their tags, as they hide files
    let rules = json!({"rules": [{"id": 0, "name": "no cats for guests", "tags": ["species:cat"], "scope": {"kind": "guests"}}]});
    let (status, _, _) = call(&fx, "PUT", "/api/v1/content-rules", Some(&fx.key), Some(rules)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, guest, _) = call(&fx, "GET", "/api/v1/hybooru/api/post?kind=all", None, None).await;
    assert_eq!(guest["total"], 3, "the cat file and the cat game are hidden from guests: {guest}");
    let (status, _, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/post/{b}"), None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, ids, _) = call(&fx, "GET", "/api/v1/hybooru/api/ids?query=species:cat", None, None).await;
    assert_eq!(ids["ids"].as_array().unwrap().len(), 0);
    // and a hidden story's text with it
    let rules = json!({"rules": [{"id": 0, "name": "no adventure for guests", "tags": ["adventure"], "scope": {"kind": "guests"}}]});
    let (status, _, _) = call(&fx, "PUT", "/api/v1/content-rules", Some(&fx.key), Some(rules)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/story/{s}/chapters/0"), None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn pages_of_files_games_and_stories_neither_repeat_nor_skip() {
    use hyrust_api_types::GameBody;
    let fx = fixture(false);
    let k = Some(fx.read_only_key.as_str());
    let lib = &fx.state.library;
    // files and games in turns, so their times interleave
    for n in 0..100u32 {
        if n % 4 == 0 {
            lib.add_game(&GameBody { title: Some(format!("Game {n}")), ..Default::default() }, None).unwrap();
        } else {
            lib.import_bytes(png(8 + n, 8, (n % 250) as u8), None, &ImportOptions::default()).unwrap();
        }
    }
    let want = 2 + 100;
    for order in ["", "order:random", "order:size", "order:posted_asc"] {
        let mut seen = Vec::new();
        for page in 0..3 {
            let (_, list, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/post?kind=all&page={page}&query={order}"), k, None).await;
            assert_eq!(list["total"], want, "{order}");
            seen.extend(list["posts"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()));
        }
        let mut unique = seen.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(seen.len(), want, "every post once, {order}");
        assert_eq!(unique.len(), want, "no post twice, {order}");
    }
    // by the time they came in, newest first: each game sits after the files imported after it
    let mut seen = Vec::new();
    for page in 0..2 {
        let (_, list, _) = call(&fx, "GET", &format!("/api/v1/hybooru/api/post?kind=all&page={page}"), k, None).await;
        seen.extend(list["posts"].as_array().unwrap().iter().map(|p| p["item"]["title"].as_str().map(str::to_string)));
    }
    let games: Vec<String> = seen.iter().flatten().cloned().collect();
    let mut sorted = games.clone();
    sorted.sort_by_key(|g| std::cmp::Reverse(g[5..].parse::<u32>().unwrap()));
    assert_eq!(games, sorted, "games newest first");
    let at = |title: &str| seen.iter().position(|t| t.as_deref() == Some(title)).unwrap();
    assert_eq!(at("Game 96"), 3, "three files came in after game 96");
    assert_eq!(at("Game 0"), want - 3, "game 0 came before every file but the fixture's two");
}

#[tokio::test]
async fn a_folder_that_is_no_game_is_not_uploaded_as_one() {
    use hyrust_api_types::GameBody;
    let fx = fixture(false);
    let id = fx.state.library.add_game(&GameBody { title: Some("Invented".into()), ..Default::default() }, None).unwrap().id;
    let bundle = |files: &[&str]| {
        let mut b = b"HYRF01\0\0".to_vec();
        for f in files {
            b.extend((f.len() as u32).to_le_bytes());
            b.extend(f.as_bytes());
            b.extend(1u64.to_le_bytes());
            b.push(b'x');
        }
        b.extend(0u32.to_le_bytes());
        b
    };
    let send = |files: &[&str], replace: bool| {
        let req = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/nexus/games/{id}/folder?replace={replace}"))
            .header("Hyrust-Access-Key", &fx.key)
            .body(Body::from(bundle(files)))
            .unwrap();
        let app = router(Arc::clone(&fx.state));
        async move { app.oneshot(req).await.unwrap().status() }
    };
    assert_eq!(send(&["a.png", "b/notes.txt"], false).await, StatusCode::BAD_REQUEST);
    assert_eq!(send(&["Game.exe", "www/js/rpg_core.js"], false).await, StatusCode::OK);
    // a patch goes on top of it; a replacement has to be a game again
    assert_eq!(send(&["www/data/Map001.json"], false).await, StatusCode::OK);
    assert_eq!(send(&["a.png"], true).await, StatusCode::BAD_REQUEST);
}

/// Importing from a path takes media and nothing else the server can read:
/// not its own database, not the system's files (found 2026-12-17).
#[tokio::test]
async fn a_path_import_takes_media_alone() {
    use serde_json::json;
    let fx = fixture(false);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.png"), png(9, 9, 77)).unwrap();
    std::fs::write(dir.path().join("secrets.txt"), "words").unwrap();
    let own = fx.state.library.root().join("hyrust.redb");
    let (s, v, _) = call(&fx, "POST", "/api/v1/import/paths", Some(&fx.key), Some(json!({"paths": [dir.path(), own]}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((v["summary"]["added"].as_u64(), v["summary"]["failed"].as_u64()), (Some(1), Some(2)), "{v}");
    let whole = if cfg!(windows) { "C:\\" } else { "/" };
    for path in ["/api/v1/import/paths", "/api/v1/jobs"] {
        let (s, v, _) = call(&fx, "POST", path, Some(&fx.key), Some(json!({"kind": "import_paths", "params": {}, "paths": [whole]}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{path}: {v}");
    }
}

/// Every answer carries the headers that keep a page to itself, and a
/// backup folder that cannot be used is the asker's mistake, not a failure.
#[tokio::test]
async fn pages_are_kept_to_themselves() {
    let fx = fixture(false);
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<!doctype html><p>app").unwrap();
    let app = hyrust_api::router_with_web(Arc::clone(&fx.state), Some(web.path().to_path_buf()));
    let booru = hyrust_api::booru::router(Arc::clone(&fx.state), None);
    for (router, path, page) in [(app.clone(), "/", true), (booru, "/login", true), (app, "/api/v1/version", false)] {
        let res = router.oneshot(Request::builder().uri(path).body(Body::empty()).unwrap()).await.unwrap();
        let h = res.headers();
        assert_eq!(h["x-content-type-options"], "nosniff", "{path}");
        assert_eq!(h.get("x-frame-options").is_some(), page, "{path}");
        assert_eq!(h.get(header::CONTENT_SECURITY_POLICY).is_some_and(|v| v.to_str().unwrap().contains("frame-ancestors 'self'")), page, "{path}");
    }
}
