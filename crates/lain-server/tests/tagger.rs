//! Integration tests for visual tagging (`lain.media.tag@1`, `/api/library/tag`,
//! `/api/catalog/{id}/tag`, `Library.tagger`, and ignoring scraped integration
//! genres on tagger-enabled libraries).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use lain_bridge::tagger::{CAP_MEDIA_TAG, ID as TAGGER_ID};
use lain_core::{Error, Provider};
use lain_server::app::{App, Config};
use lain_server::gateway;

struct MockTagger {
    calls: AtomicUsize,
}

impl MockTagger {
    fn new() -> Self {
        MockTagger { calls: AtomicUsize::new(0) }
    }
}

impl Provider for MockTagger {
    fn id(&self) -> &str {
        TAGGER_ID
    }

    fn capabilities(&self) -> Vec<String> {
        vec![CAP_MEDIA_TAG.into()]
    }

    fn health(&self) -> Result<(), Error> {
        Ok(())
    }

    fn invoke(&self, cap: &str, op: &str, input: Value) -> Result<Value, Error> {
        if cap != CAP_MEDIA_TAG {
            return Err(Error::invalid("wrong cap"));
        }
        match op {
            "health" => Ok(json!({"status": "ok", "service": "lain-tagger", "taxonomy_version": "v1"})),
            "unload" => Ok(json!({"status": "ok", "unloaded": true})),
            "tag" | "" => {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let model = input["model"].as_str().unwrap_or("joytag");
                assert!(model == "joytag" || model == "haruka", "unexpected model {model}");
                let path = input["path"].as_str().unwrap_or("");
                let tags = if model == "haruka" {
                    vec!["POV", "Cosplay", "School Uniform"]
                } else {
                    let _ = path;
                    vec!["POV", "Lingerie"]
                };
                Ok(json!({
                    "tags": tags,
                    "model": model,
                    "device": "cpu",
                    "frames_extracted": 8,
                    "frames_used": 8,
                    "taxonomy_version": "v1",
                    "ms": 12
                }))
            }
            _ => Err(Error::invalid("unknown op")),
        }
    }
}

fn spawn(app: Arc<App>) -> (tokio::runtime::Runtime, String) {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let addr = rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = gateway::router(app);
        tokio::spawn(async move {
            let _ = axum::serve(listener, router.into_make_service_with_connect_info::<std::net::SocketAddr>()).await;
        });
        addr
    });
    (rt, format!("http://{addr}"))
}

fn call(base: &str, method: &str, path: &str, token: &str, body: Option<Value>) -> (u16, Value) {
    let ep = lain_bridge::http1::Endpoint::parse(base).unwrap();
    let req = lain_bridge::http1::Request {
        bearer: (!token.is_empty()).then_some(token),
        json: body.as_ref(),
        timeout: Duration::from_secs(10),
        max_body: 4 << 20,
        ..lain_bridge::http1::Request::new(method, path)
    };
    let res = lain_bridge::http1::send(&ep, &req).unwrap();
    (res.status, res.json().unwrap_or(Value::Null))
}

#[test]
fn visual_tagger_replaces_noisy_genres_preserves_synopsis_and_skips_stamped_items() {
    let dir = lain_store::test_dir("rs-tagger");
    let data = dir.join("data");
    let live_dir = dir.join("liveAction");
    let anime_dir = dir.join("hentai2D");
    std::fs::create_dir_all(&live_dir).unwrap();
    std::fs::create_dir_all(&anime_dir).unwrap();
    std::fs::write(live_dir.join("Clip_One.mp4"), b"fake video bytes").unwrap();
    std::fs::write(anime_dir.join("Episode_01.mp4"), b"fake anime bytes").unwrap();

    let mut cfg = Config::new(&data, "0.3.2-test");
    cfg.offline = true;
    cfg.watch = false;
    cfg.list_sync = false;
    cfg.auto_enrich = false;
    let app = App::open(cfg).unwrap();
    let mock = Arc::new(MockTagger::new());
    app.registry.register(mock.clone());

    let (_rt, base) = spawn(app.clone());

    // Setup admin + manager accounts.
    let (st, _) = call(&base, "POST", "/api/setup", "", Some(json!({"username": "admin", "password": "password123"})));
    assert_eq!(st, 201);
    let (st, admin_login) =
        call(&base, "POST", "/api/auth/login", "", Some(json!({"username": "admin", "password": "password123"})));
    assert_eq!(st, 200);
    let admin = admin_login["token"].as_str().unwrap().to_string();

    let (st, _) = call(
        &base,
        "POST",
        "/api/users",
        &admin,
        Some(json!({"username": "mgr", "password": "password123", "role": "manager"})),
    );
    assert_eq!(st, 201);
    let (st, mgr_login) =
        call(&base, "POST", "/api/auth/login", "", Some(json!({"username": "mgr", "password": "password123"})));
    assert_eq!(st, 200);
    let mgr = mgr_login["token"].as_str().unwrap().to_string();

    // Create two libraries.
    let (st, live_lib) = call(
        &base,
        "POST",
        "/api/libraries",
        &admin,
        Some(json!({"name": "liveAction", "type": "video", "path": live_dir.to_string_lossy()})),
    );
    assert_eq!(st, 201);
    let live_id = live_lib["id"].as_str().unwrap().to_string();

    let (st, anime_lib) = call(
        &base,
        "POST",
        "/api/libraries",
        &admin,
        Some(json!({"name": "hentai2D", "type": "anime", "path": anime_dir.to_string_lossy()})),
    );
    assert_eq!(st, 201);
    let anime_id = anime_lib["id"].as_str().unwrap().to_string();

    // Managers cannot change tagger; invalid tagger rejected; admin succeeds.
    let (st, _) = call(&base, "PATCH", &format!("/api/libraries/{live_id}"), &mgr, Some(json!({"tagger": "joytag"})));
    assert_eq!(st, 403);
    let (st, _) = call(&base, "PATCH", &format!("/api/libraries/{live_id}"), &admin, Some(json!({"tagger": "bad"})));
    assert_eq!(st, 400);

    // First import noisy scraped tags while tagger is still off on anime_lib (simulating historical scraper pollution).
    let (st, key_resp) = call(
        &base,
        "POST",
        "/api/integrations",
        &admin,
        Some(json!({"name": "importer", "libraries": [live_id, anime_id]})),
    );
    assert_eq!(st, 201);
    let int_key = key_resp["key"].as_str().unwrap().to_string();

    let (st, _) = call(
        &base,
        "PUT",
        &format!("/api/integration/libraries/{anime_id}/files"),
        &int_key,
        Some(json!({
            "files": [{
                "path": "Episode_01.mp4",
                "kind": "video",
                "title": "Sample Anime Title",
                "genres": ["FAQ", "Trust & Safety", "first person", "pov"],
                "synopsis": "Preserved anime synopsis."
            }]
        })),
    );
    assert_eq!(st, 200);

    // Enable joytag on liveAction and haruka on hentai2D.
    let (st, patched_live) =
        call(&base, "PATCH", &format!("/api/libraries/{live_id}"), &admin, Some(json!({"tagger": "joytag"})));
    assert_eq!(st, 200);
    assert_eq!(patched_live["tagger"], "joytag");
    let (st, patched_anime) =
        call(&base, "PATCH", &format!("/api/libraries/{anime_id}"), &admin, Some(json!({"tagger": "haruka"})));
    assert_eq!(st, 200);
    assert_eq!(patched_anime["tagger"], "haruka");

    // Importing into liveAction (tagger already enabled) ignores scraped genres while keeping synopsis!
    let (st, _) = call(
        &base,
        "PUT",
        &format!("/api/integration/libraries/{live_id}/files"),
        &int_key,
        Some(json!({
            "files": [{
                "path": "Clip_One.mp4",
                "kind": "video",
                "title": "Sample Live Clip",
                "genres": ["FAQ", "18 a 25 anos", "junk tag"],
                "synopsis": "Preserved live synopsis."
            }]
        })),
    );
    assert_eq!(st, 200);

    // Scan so items enter the catalog.
    let (st, _) = call(&base, "POST", "/api/library/scan", &admin, None);
    assert_eq!(st, 202);
    for _ in 0..80 {
        let (_, s) = call(&base, "GET", "/api/library/scan", &admin, None);
        if s["state"] == "done" {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let (_, cat) = call(&base, "GET", "/api/catalog?limit=50", &admin, None);
    let items = cat["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let live_item_id = items.iter().find(|i| i["library_id"] == live_id).unwrap()["id"].as_str().unwrap().to_string();
    let anime_item_id = items.iter().find(|i| i["library_id"] == anime_id).unwrap()["id"].as_str().unwrap().to_string();

    // Confirm live_item ignored scraped genres at import time, keeping synopsis.
    let (st, live_enr) = call(&base, "GET", &format!("/api/catalog/{live_item_id}/enrich"), &admin, None);
    assert_eq!(st, 200);
    assert_eq!(live_enr["synopsis"], "Preserved live synopsis.");
    assert!(live_enr.get("genres").is_none() || live_enr["genres"].as_array().unwrap().is_empty());

    // Trigger full library visual tagging pass.
    let (st, _) = call(&base, "POST", "/api/library/tag", &admin, Some(json!({})));
    assert_eq!(st, 202);
    let mut final_tag = Value::Null;
    for _ in 0..80 {
        let (_, ts) = call(&base, "GET", "/api/library/tag", &admin, None);
        if ts["state"] == "done" {
            final_tag = ts;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(final_tag["state"], "done");
    assert_eq!(final_tag["tagged"], 2);
    assert_eq!(final_tag["skipped"].as_i64().unwrap_or(0), 0);
    assert_eq!(mock.calls.load(Ordering::SeqCst), 2);

    // Check overlays: noisy genres replaced with canonical tags, synopsis preserved!
    let (_, anime_enr) = call(&base, "GET", &format!("/api/catalog/{anime_item_id}/enrich"), &admin, None);
    assert_eq!(anime_enr["synopsis"], "Preserved anime synopsis.");
    assert_eq!(anime_enr["genres"], json!(["POV", "Cosplay", "School Uniform"]));

    let (_, live_enr) = call(&base, "GET", &format!("/api/catalog/{live_item_id}/enrich"), &admin, None);
    assert_eq!(live_enr["synopsis"], "Preserved live synopsis.");
    assert_eq!(live_enr["genres"], json!(["POV", "Lingerie"]));

    // Second pass without force skips both stamped items (0 extra model calls).
    let (st, _) = call(&base, "POST", "/api/library/tag", &admin, Some(json!({})));
    assert_eq!(st, 202);
    for _ in 0..80 {
        let (_, ts) = call(&base, "GET", "/api/library/tag", &admin, None);
        if ts["state"] == "done" && ts["skipped"] == 2 {
            final_tag = ts;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(final_tag["tagged"], 0);
    assert_eq!(final_tag["skipped"], 2);
    assert_eq!(mock.calls.load(Ordering::SeqCst), 2);

    // Single-item re-tag endpoint works and rejects unsupported model names.
    let (st, _) = call(&base, "POST", &format!("/api/catalog/{live_item_id}/tag?model=nope"), &admin, None);
    assert_eq!(st, 400);
    let (st, single) = call(&base, "POST", &format!("/api/catalog/{live_item_id}/tag"), &admin, None);
    assert_eq!(st, 200);
    assert_eq!(single["genres"], json!(["POV", "Lingerie"]));
    assert_eq!(single["synopsis"], "Preserved live synopsis.");
    assert_eq!(mock.calls.load(Ordering::SeqCst), 3);

    // Re-importing via integration preserves canonical tags on a tagger-enabled library.
    let (st, _) = call(
        &base,
        "PUT",
        &format!("/api/integration/libraries/{live_id}/files"),
        &int_key,
        Some(json!({
            "files": [{
                "path": "Clip_One.mp4",
                "kind": "video",
                "title": "Sample Live Clip",
                "genres": ["FAQ", "garbage"],
                "synopsis": "Updated synopsis."
            }]
        })),
    );
    assert_eq!(st, 200);
    let (_, after_reimport) = call(&base, "GET", &format!("/api/catalog/{live_item_id}/enrich"), &admin, None);
    assert_eq!(after_reimport["synopsis"], "Updated synopsis.");
    assert_eq!(after_reimport["genres"], json!(["POV", "Lingerie"]));

    app.shutdown();
    std::fs::remove_dir_all(dir).ok();
}

struct BatchMockTagger {
    batch_calls: AtomicUsize,
    single_calls: AtomicUsize,
}

impl BatchMockTagger {
    fn new() -> Self {
        BatchMockTagger { batch_calls: AtomicUsize::new(0), single_calls: AtomicUsize::new(0) }
    }
}

impl Provider for BatchMockTagger {
    fn id(&self) -> &str {
        TAGGER_ID
    }

    fn capabilities(&self) -> Vec<String> {
        vec![CAP_MEDIA_TAG.into()]
    }

    fn health(&self) -> Result<(), Error> {
        Ok(())
    }

    fn invoke(&self, cap: &str, op: &str, input: Value) -> Result<Value, Error> {
        if cap != CAP_MEDIA_TAG {
            return Err(Error::invalid("wrong cap"));
        }
        match op {
            "health" => Ok(json!({"status": "ok", "service": "lain-tagger", "taxonomy_version": "v1"})),
            "unload" => Ok(json!({"status": "ok", "unloaded": true})),
            "tag" | "" => {
                self.single_calls.fetch_add(1, Ordering::SeqCst);
                Ok(json!({
                    "tags": ["POV"],
                    "model": "joytag",
                    "device": "cuda",
                    "frames_extracted": 8,
                    "frames_used": 8,
                    "taxonomy_version": "v1",
                    "ms": 5
                }))
            }
            "tag_batch" => {
                self.batch_calls.fetch_add(1, Ordering::SeqCst);
                let items = input["items"].as_array().unwrap();
                let mut results = Vec::with_capacity(items.len());
                for item in items {
                    let path = item["path"].as_str().unwrap_or("");
                    if path.contains("Broken") {
                        results.push(json!({"ok": false, "status": 500, "error": "corrupt clip"}));
                    } else if path.contains("Alpha") {
                        results.push(json!({
                            "ok": true,
                            "tags": ["POV", "Cosplay"],
                            "model": "joytag",
                            "device": "cuda",
                            "frames_extracted": 8,
                            "frames_used": 8,
                            "taxonomy_version": "v1",
                            "ms": 10
                        }));
                    } else {
                        results.push(json!({
                            "ok": true,
                            "tags": ["Solo", "Lingerie"],
                            "model": "joytag",
                            "device": "cuda",
                            "frames_extracted": 8,
                            "frames_used": 8,
                            "taxonomy_version": "v1",
                            "ms": 10
                        }));
                    }
                }
                Ok(json!({"results": results, "ms": 25, "gpu_ms": 20}))
            }
            _ => Err(Error::invalid("unknown op")),
        }
    }
}

#[test]
fn visual_tagger_uses_pipelined_batch_commits_and_isolates_item_errors() {
    let dir = lain_store::test_dir("rs-tagger-batch");
    let data = dir.join("data");
    let media_dir = dir.join("clips");
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::write(media_dir.join("Alpha_01.mp4"), b"fake bytes a").unwrap();
    std::fs::write(media_dir.join("Beta_02.mp4"), b"fake bytes b").unwrap();
    std::fs::write(media_dir.join("Broken_03.mp4"), b"fake bytes c").unwrap();

    let mut cfg = Config::new(&data, "0.3.2-test");
    cfg.offline = true;
    cfg.watch = false;
    cfg.list_sync = false;
    cfg.auto_enrich = false;
    let app = App::open(cfg).unwrap();
    let mock = Arc::new(BatchMockTagger::new());
    app.registry.register(mock.clone());

    let (_rt, base) = spawn(app.clone());

    let (st, _) = call(&base, "POST", "/api/setup", "", Some(json!({"username": "admin", "password": "password123"})));
    assert_eq!(st, 201);
    let (st, login) =
        call(&base, "POST", "/api/auth/login", "", Some(json!({"username": "admin", "password": "password123"})));
    assert_eq!(st, 200);
    let admin = login["token"].as_str().unwrap().to_string();

    let (st, lib) = call(
        &base,
        "POST",
        "/api/libraries",
        &admin,
        Some(json!({"name": "clips", "type": "video", "path": media_dir.to_string_lossy()})),
    );
    assert_eq!(st, 201);
    let lib_id = lib["id"].as_str().unwrap().to_string();
    let (st, _) = call(&base, "PATCH", &format!("/api/libraries/{lib_id}"), &admin, Some(json!({"tagger": "joytag"})));
    assert_eq!(st, 200);

    let (st, _) = call(&base, "POST", "/api/library/scan", &admin, None);
    assert_eq!(st, 202);
    for _ in 0..80 {
        let (_, s) = call(&base, "GET", "/api/library/scan", &admin, None);
        if s["state"] == "done" {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let (st, _) = call(&base, "POST", "/api/library/tag", &admin, Some(json!({})));
    assert_eq!(st, 202);
    let mut final_tag = Value::Null;
    for _ in 0..80 {
        let (_, ts) = call(&base, "GET", "/api/library/tag", &admin, None);
        if ts["state"] == "done" {
            final_tag = ts;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(final_tag["state"], "done");
    assert_eq!(final_tag["total"], 3);
    assert_eq!(final_tag["done"], 3);
    assert_eq!(final_tag["tagged"], 2);
    assert_eq!(final_tag["failed"], 1);
    assert_eq!(mock.batch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(mock.single_calls.load(Ordering::SeqCst), 0);

    let (_, cat) = call(&base, "GET", "/api/catalog?limit=50", &admin, None);
    let items = cat["items"].as_array().unwrap();
    let alpha_id =
        items.iter().find(|i| i["file_path"].as_str().unwrap_or("").contains("Alpha")).unwrap()["id"].as_str().unwrap();
    let beta_id =
        items.iter().find(|i| i["file_path"].as_str().unwrap_or("").contains("Beta")).unwrap()["id"].as_str().unwrap();

    let (_, alpha_enr) = call(&base, "GET", &format!("/api/catalog/{alpha_id}/enrich"), &admin, None);
    assert_eq!(alpha_enr["genres"], json!(["POV", "Cosplay"]));
    let (_, beta_enr) = call(&base, "GET", &format!("/api/catalog/{beta_id}/enrich"), &admin, None);
    assert_eq!(beta_enr["genres"], json!(["Solo", "Lingerie"]));

    // Second pass skips the 2 stamped items and retries only the failed clip.
    let (st, _) = call(&base, "POST", "/api/library/tag", &admin, Some(json!({})));
    assert_eq!(st, 202);
    for _ in 0..80 {
        let (_, ts) = call(&base, "GET", "/api/library/tag", &admin, None);
        if ts["state"] == "done" && ts["skipped"] == 2 {
            final_tag = ts;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(final_tag["skipped"], 2);
    assert_eq!(final_tag["total"], 1);
    assert_eq!(final_tag["failed"], 1);
    assert_eq!(mock.batch_calls.load(Ordering::SeqCst), 2);

    app.shutdown();
    std::fs::remove_dir_all(dir).ok();
}

struct SlowCancellableTagger {
    calls: AtomicUsize,
    unloads: AtomicUsize,
    first_started: std::sync::Barrier,
    release_first: std::sync::Barrier,
}

impl SlowCancellableTagger {
    fn new() -> Self {
        SlowCancellableTagger {
            calls: AtomicUsize::new(0),
            unloads: AtomicUsize::new(0),
            first_started: std::sync::Barrier::new(2),
            release_first: std::sync::Barrier::new(2),
        }
    }
}

impl Provider for SlowCancellableTagger {
    fn id(&self) -> &str {
        TAGGER_ID
    }

    fn capabilities(&self) -> Vec<String> {
        vec![CAP_MEDIA_TAG.into()]
    }

    fn health(&self) -> Result<(), Error> {
        Ok(())
    }

    fn invoke(&self, cap: &str, op: &str, input: Value) -> Result<Value, Error> {
        if cap != CAP_MEDIA_TAG {
            return Err(Error::invalid("wrong cap"));
        }
        match op {
            "health" => {
                // Report cpu so batch size is 1 item per chunk and stop lands right after item 1.
                Ok(json!({"status": "ok", "service": "lain-tagger", "taxonomy_version": "v1", "device": "cpu"}))
            }
            "unload" => {
                self.unloads.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"status": "ok", "unloaded": true}))
            }
            "tag_batch" => {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    self.first_started.wait();
                    self.release_first.wait();
                }
                let items = input["items"].as_array().unwrap();
                let results: Vec<Value> = items
                    .iter()
                    .map(|_| {
                        json!({
                            "ok": true,
                            "tags": ["POV"],
                            "model": "joytag",
                            "device": "cpu",
                            "frames_extracted": 8,
                            "frames_used": 8,
                            "taxonomy_version": "v1",
                            "ms": 10
                        })
                    })
                    .collect();
                Ok(json!({"results": results, "ms": 10, "gpu_ms": 8}))
            }
            _ => Err(Error::invalid("unknown op")),
        }
    }
}

#[test]
fn visual_tagger_stop_cancels_mid_pass_unloads_and_resumes_cleanly() {
    let dir = lain_store::test_dir("rs-tagger-stop");
    let data = dir.join("data");
    let media_dir = dir.join("clips");
    std::fs::create_dir_all(&media_dir).unwrap();
    for i in 1..=4 {
        std::fs::write(media_dir.join(format!("Clip_{i:02}.mp4")), format!("bytes {i}")).unwrap();
    }

    let mut cfg = Config::new(&data, "0.3.2-test");
    cfg.offline = true;
    cfg.watch = false;
    cfg.list_sync = false;
    cfg.auto_enrich = false;
    let app = App::open(cfg).unwrap();
    let mock = Arc::new(SlowCancellableTagger::new());
    app.registry.register(mock.clone());

    let (_rt, base) = spawn(app.clone());

    let (st, _) = call(&base, "POST", "/api/setup", "", Some(json!({"username": "admin", "password": "password123"})));
    assert_eq!(st, 201);
    let (st, login) =
        call(&base, "POST", "/api/auth/login", "", Some(json!({"username": "admin", "password": "password123"})));
    assert_eq!(st, 200);
    let admin = login["token"].as_str().unwrap().to_string();

    let (st, _) = call(
        &base,
        "POST",
        "/api/users",
        &admin,
        Some(json!({"username": "mgr", "password": "password123", "role": "manager"})),
    );
    assert_eq!(st, 201);
    let (st, mgr_login) =
        call(&base, "POST", "/api/auth/login", "", Some(json!({"username": "mgr", "password": "password123"})));
    assert_eq!(st, 200);
    let mgr = mgr_login["token"].as_str().unwrap().to_string();

    let (st, lib) = call(
        &base,
        "POST",
        "/api/libraries",
        &admin,
        Some(json!({"name": "clips", "type": "video", "path": media_dir.to_string_lossy()})),
    );
    assert_eq!(st, 201);
    let lib_id = lib["id"].as_str().unwrap().to_string();
    let (st, _) = call(&base, "PATCH", &format!("/api/libraries/{lib_id}"), &admin, Some(json!({"tagger": "joytag"})));
    assert_eq!(st, 200);

    let (st, _) = call(&base, "POST", "/api/library/scan", &admin, None);
    assert_eq!(st, 202);
    for _ in 0..80 {
        let (_, s) = call(&base, "GET", "/api/library/scan", &admin, None);
        if s["state"] == "done" {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    // Managers cannot stop visual tagging.
    let (st, _) = call(&base, "DELETE", "/api/library/tag", &mgr, None);
    assert_eq!(st, 403);

    // Start tagging; wait until item 1 is mid-flight, then request Stop.
    let (st, _) = call(&base, "POST", "/api/library/tag", &admin, Some(json!({})));
    assert_eq!(st, 202);
    mock.first_started.wait();

    let (st, stop_reply) = call(&base, "DELETE", "/api/library/tag", &admin, None);
    assert_eq!(st, 200);
    assert_eq!(stop_reply["state"], "stopping");
    assert_eq!(stop_reply["device"], "cpu");
    mock.release_first.wait();

    let mut stopped_status = Value::Null;
    for _ in 0..80 {
        let (_, ts) = call(&base, "GET", "/api/library/tag", &admin, None);
        if ts["state"] == "stopped" {
            stopped_status = ts;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(stopped_status["state"], "stopped");
    assert_eq!(stopped_status["done"], 1);
    assert_eq!(stopped_status["tagged"], 1);
    assert_eq!(stopped_status["total"], 4);
    assert_eq!(mock.calls.load(Ordering::SeqCst), 1);
    assert_eq!(mock.unloads.load(Ordering::SeqCst), 1);

    // Resuming skips the 1 completed item and finishes the remaining 3.
    let (st, _) = call(&base, "POST", "/api/library/tag", &admin, Some(json!({})));
    assert_eq!(st, 202);
    let mut done_status = Value::Null;
    for _ in 0..80 {
        let (_, ts) = call(&base, "GET", "/api/library/tag", &admin, None);
        if ts["state"] == "done" {
            done_status = ts;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(done_status["state"], "done");
    assert_eq!(done_status["skipped"], 1);
    assert_eq!(done_status["tagged"], 3);
    assert_eq!(done_status["total"], 3);
    assert_eq!(mock.calls.load(Ordering::SeqCst), 4);
    assert_eq!(mock.unloads.load(Ordering::SeqCst), 2);

    app.shutdown();
    std::fs::remove_dir_all(dir).ok();
}
