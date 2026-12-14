//! The MCP server against a real daemon on a loopback port: tool listing
//! follows the key's permissions, and calls reach the library.

use std::sync::Arc;

use hyrust_core::Permission;
use hyrust_library::{ImportOptions, Library};
use serde_json::{Value, json};

fn png(seed: u8) -> Vec<u8> {
    let mut img = image::RgbImage::new(16, 16);
    img.put_pixel(2, 2, image::Rgb([seed, 0, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Start a daemon in a background runtime; returns its url and two keys.
fn daemon() -> (tempfile::TempDir, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::init(dir.path()).unwrap();
    let opts = ImportOptions {
        tags: vec!["creator:painter".parse().unwrap(), "hat".parse().unwrap()],
        ..Default::default()
    };
    lib.import_bytes(png(1), None, &opts).unwrap();
    lib.import_bytes(png(2), None, &ImportOptions::default())
        .unwrap();
    let all = lib
        .create_access_key("agent-all", &Permission::ALL, hyrust_core::Role::Admin)
        .unwrap();
    let tags_only = lib
        .create_access_key("agent-tags", &[Permission::SearchForAndFetchFiles, Permission::EditFileTags], hyrust_core::Role::Admin)
        .unwrap();
    let library = Arc::new(lib);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let fetcher =
                Arc::new(hyrust_net::Fetcher::new(hyrust_net::NetConfig::default()).unwrap());
            let jobs = hyrust_jobs::Runner::new(Arc::clone(&library), fetcher, 1);
            jobs.start();
            let nexus = hyrust_api::nexus_for(&library, &jobs);
            let state = Arc::new(hyrust_api::AppState {
                library,
                config: hyrust_api::ApiConfig { no_auth: false, ..Default::default() },
                jobs,
                hydrus: hyrust_api::hydrus::HydrusState::new(),
                metrics: Default::default(),
                setup: Default::default(),
                backup: Default::default(),
                guard: Default::default(),
                nexus,
            });
            hyrust_api::serve(state, addr, None, None).await.unwrap();
        });
    });
    for _ in 0..100 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    (dir, format!("http://{addr}"), all, tags_only)
}

fn call(server: &hyrust_mcp::Server, tool: &str, args: Value) -> Value {
    let reply = server
        .handle(&json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": tool, "arguments": args } }))
        .expect("a response");
    reply["result"].clone()
}

fn text_json(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().unwrap_or("null");
    serde_json::from_str(text).unwrap_or(Value::String(text.to_string()))
}

#[test]
fn tools_follow_permissions_and_calls_work() {
    let (_dir, url, all, tags_only) = daemon();

    let limited = hyrust_mcp::Server::connect(&url, Some(&tags_only)).unwrap();
    let init = limited
        .handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }))
        .unwrap();
    assert_eq!(
        init["result"]["protocolVersion"],
        hyrust_mcp::PROTOCOL_VERSION
    );
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("edit_file_tags")
    );
    assert!(
        limited
            .handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .is_none()
    );
    let list = limited
        .handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .unwrap();
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"search_files") && names.contains(&"add_tags"),
        "{names:?}"
    );
    assert!(
        !names.contains(&"trash_files") && !names.contains(&"purge_files"),
        "{names:?}"
    );

    // A tags-only key cannot delete even by naming the tool.
    let denied = call(&limited, "trash_files", json!({ "ids": [1] }));
    assert_eq!(denied["isError"], true, "{denied}");

    let found = text_json(&call(
        &limited,
        "search_files",
        json!({ "terms": ["creator:painter"] }),
    ));
    assert_eq!(found["total"], 1, "{found}");
    let id = found["files"][0]["id"].as_u64().unwrap();
    assert_eq!(found["files"][0]["creators"][0], "painter");

    let changed = call(
        &limited,
        "add_tags",
        json!({ "ids": [id], "tags": ["reviewed by agent", "series:test"] }),
    );
    assert!(
        changed["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("2 mapping"),
        "{changed}"
    );
    let detail = text_json(&call(&limited, "get_file", json!({ "id": id })));
    let tags: Vec<String> = detail["tags"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| {
            s["tags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap().to_string())
        })
        .collect();
    assert!(tags.contains(&"series:test".to_string()), "{tags:?}");

    let thumb = call(&limited, "get_thumbnail", json!({ "id": id }));
    assert_eq!(thumb["content"][0]["type"], "image");
    assert!(
        thumb["content"][0]["mimeType"]
            .as_str()
            .unwrap()
            .starts_with("image/")
    );
    let image = call(&limited, "get_file_image", json!({ "id": id }));
    assert_eq!(image["content"][0]["type"], "image");
    assert_eq!(image["content"][0]["mimeType"], "image/png");

    let summary = text_json(&call(&limited, "tag_summary", json!({ "ids": [id] })));
    assert!(
        summary
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["tag"] == "hat"),
        "{summary}"
    );

    // The full key can archive, trash and purge.
    let full = hyrust_mcp::Server::connect(&url, Some(&all)).unwrap();
    let list = full
        .handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }))
        .unwrap();
    assert!(list["result"]["tools"].as_array().unwrap().len() >= 20);
    let archived = call(&full, "archive_files", json!({ "ids": [id] }));
    assert!(
        archived["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("1 file"),
        "{archived}"
    );
    let trashed = call(
        &full,
        "trash_files",
        json!({ "ids": [id], "reason": "agent decided" }),
    );
    assert!(
        trashed["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("1 file"),
        "{trashed}"
    );
    let in_trash = text_json(&call(
        &full,
        "search_files",
        json!({ "terms": [], "file_domain": "trash" }),
    ));
    assert_eq!(in_trash["total"], 1, "{in_trash}");
    let purged = text_json(&call(&full, "purge_files", json!({ "ids": [id] })));
    assert_eq!(purged["purged"][0], id, "{purged}");

    let stats = text_json(&call(&full, "library_stats", json!({})));
    assert_eq!(stats["domains"][0]["files"], 1, "{stats}");
    let unknown = full
        .handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "nope" }))
        .unwrap();
    assert_eq!(unknown["error"]["code"], -32601);
}
