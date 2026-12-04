//! Visual media tagging pass (`lain.media.tag@1`): extracts spread keyframes
//! through the `lain-metadata-tagger` bridge (JoyTag) and replaces noisy
//! metadata genres with standardized canonical tags, while preserving existing
//! titles, synopses, posters, and covers.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use lain_api::{CatalogItem, Enrichment, Library, TagRequest, TagStatus};
use lain_bridge::tagger::CAP_MEDIA_TAG;
use lain_core::Error;
use lain_store::{Bucket, Store};

use crate::app::App;
use crate::catalog::CAP_CATALOG_READ;
use crate::events::Scope;
use crate::libraries::Libraries;
use crate::roots::Roots;

/// Overlay provider id when an item had no existing overlay before tagging.
pub const TAGGER_PROVIDER_ID: &str = "lain-tagger";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagStamp {
    pub model: String,
    pub taxonomy_version: String,
    pub size: i64,
    pub tagged_at: i64,
}

fn stamp_key(item_id: &str) -> Vec<u8> {
    format!("t\0{item_id}").into_bytes()
}

pub fn read_stamp(store: &Store, item_id: &str) -> Option<TagStamp> {
    store
        .read(|tx| tx.get(Bucket::MetadataCache, &stamp_key(item_id)))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
}

pub fn write_stamp(store: &Store, item_id: &str, stamp: &TagStamp) -> Result<(), lain_store::StoreError> {
    store.write(|tx| tx.put_json(Bucket::MetadataCache, &stamp_key(item_id), stamp))
}

/// Number of videos pipelined per `tag_batch` call on CUDA (~5s per chunk,
/// saturating the CPU producer pool while keeping Stop responsive). On CPU
/// fallback (`~6s/video`), batches shrink to 1 item so Stop lands promptly.
const TAG_BATCH_SIZE_CUDA: usize = 8;
const TAG_BATCH_SIZE_CPU: usize = 1;
const TAG_BATCH_WORKERS: u32 = 4;

#[derive(Debug, Deserialize)]
struct TagAnswer {
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    model: String,
    #[serde(default)]
    device: String,
    #[serde(default)]
    taxonomy_version: String,
}

#[derive(Debug, Deserialize)]
struct TagBatchEntry {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    error: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    model: String,
    #[serde(default)]
    device: String,
    #[serde(default)]
    taxonomy_version: String,
}

#[derive(Debug, Deserialize)]
struct TagBatchAnswer {
    #[serde(default)]
    results: Vec<TagBatchEntry>,
}

fn clean_tags(raw_tags: Vec<String>) -> Vec<String> {
    let mut tags = Vec::new();
    for raw in raw_tags {
        let g = raw.trim();
        if !g.is_empty() && !tags.iter().any(|x: &String| x.eq_ignore_ascii_case(g)) {
            tags.push(g.to_string());
        }
    }
    tags
}

fn build_enrichment(
    store: &Store,
    item: &CatalogItem,
    requested_model: &str,
    raw_tags: Vec<String>,
    ans_model: String,
    ans_taxonomy: String,
    now: i64,
) -> (Enrichment, TagStamp) {
    let tags = clean_tags(raw_tags);
    let model_used = if ans_model.is_empty() { requested_model.to_string() } else { ans_model };
    let tax_ver = if ans_taxonomy.is_empty() { "v1".to_string() } else { ans_taxonomy };
    let updated = match lain_metadata::store::get(store, &item.id) {
        Some(mut existing) => {
            existing.genres = tags;
            existing
        }
        None => Enrichment {
            item_id: item.id.clone(),
            provider: TAGGER_PROVIDER_ID.into(),
            remote_id: model_used.clone(),
            title: item.title.clone(),
            year: item.year,
            genres: tags,
            synopsis: String::new(),
            poster: String::new(),
            cover: String::new(),
            fetched_at: now,
        },
    };
    let stamp = TagStamp { model: model_used, taxonomy_version: tax_ver, size: item.size, tagged_at: now };
    (updated, stamp)
}

/// Tags one item through `lain.media.tag@1` and writes its canonical genres to
/// `Bucket::Enrichments`, preserving any existing title/synopsis/artwork.
pub fn tag_item(app: &App, item: &CatalogItem, model: &str) -> Result<Enrichment, Error> {
    tag_item_with_device(app, item, model).map(|(enr, _)| enr)
}

fn tag_item_with_device(app: &App, item: &CatalogItem, model: &str) -> Result<(Enrichment, String), Error> {
    if item.file_path.is_empty() {
        return Err(Error::not_found("item has no local file path"));
    }
    let (out, _) = app.registry.call_one(
        CAP_MEDIA_TAG,
        "tag",
        json!({
            "path": item.file_path,
            "model": model,
            "title": item.title,
        }),
    )?;
    let ans: TagAnswer =
        serde_json::from_value(out).map_err(|e| Error::internal(format!("bad tagger response: {e}")))?;
    let device = ans.device;
    let now = lain_core::now_unix();
    let (updated, stamp) = build_enrichment(&app.store, item, model, ans.tags, ans.model, ans.taxonomy_version, now);
    app.store
        .write(|tx| {
            tx.put_json(Bucket::Enrichments, item.id.as_bytes(), &updated)?;
            tx.put_json(Bucket::MetadataCache, &stamp_key(&item.id), &stamp)
        })
        .map_err(|e| Error::internal(e.to_string()))?;
    Ok((updated, device))
}

/// Tags a slice of items in one pipelined `tag_batch` call and commits all
/// resulting enrichments + stamps in a single `redb` write transaction.
fn tag_chunk(app: &App, chunk: &[(CatalogItem, String, &'static str)]) -> Result<(i64, i64, String), Error> {
    let payload_items: Vec<Value> = chunk
        .iter()
        .map(|(item, _, model)| {
            json!({
                "path": item.file_path,
                "model": model,
                "title": item.title,
            })
        })
        .collect();
    let (out, _) = app.registry.call_one(
        CAP_MEDIA_TAG,
        "tag_batch",
        json!({
            "items": payload_items,
            "workers": TAG_BATCH_WORKERS,
        }),
    )?;
    let ans: TagBatchAnswer =
        serde_json::from_value(out).map_err(|e| Error::internal(format!("bad tag_batch response: {e}")))?;
    if ans.results.len() != chunk.len() {
        return Err(Error::internal(format!(
            "tag_batch returned {} results for {} items",
            ans.results.len(),
            chunk.len()
        )));
    }
    let now = lain_core::now_unix();
    let mut updates: Vec<(String, Enrichment, TagStamp)> = Vec::with_capacity(chunk.len());
    let mut batch_failed: i64 = 0;
    let mut device = String::new();

    for ((item, _, model), entry) in chunk.iter().zip(ans.results) {
        if !entry.ok {
            batch_failed += 1;
            let err = if entry.error.is_empty() { "tag failed" } else { entry.error.as_str() };
            tracing::warn!(item = %item.id, model, err, "visual tag failed");
            continue;
        }
        if !entry.device.is_empty() && entry.device != "none" {
            device = entry.device;
        }
        let (updated, stamp) =
            build_enrichment(&app.store, item, model, entry.tags, entry.model, entry.taxonomy_version, now);
        updates.push((item.id.clone(), updated, stamp));
    }

    let batch_tagged = updates.len() as i64;
    if !updates.is_empty() {
        app.store
            .write(|tx| {
                for (item_id, updated, stamp) in &updates {
                    tx.put_json(Bucket::Enrichments, item_id.as_bytes(), updated)?;
                    tx.put_json(Bucket::MetadataCache, &stamp_key(item_id), stamp)?;
                }
                Ok(())
            })
            .map_err(|e| Error::internal(e.to_string()))?;
    }
    Ok((batch_tagged, batch_failed, device))
}

#[derive(Default)]
struct TagRun {
    status: TagStatus,
    queued: Option<TagRequest>,
}

enum PassOutcome {
    Done,
    Stopped,
}

/// Single-flight background controller for library-wide visual tagging.
pub struct TagController {
    app: OnceLock<Weak<App>>,
    run: Mutex<TagRun>,
    cancel: AtomicBool,
    paused: AtomicBool,
}

impl Default for TagController {
    fn default() -> Self {
        Self::new()
    }
}

impl TagController {
    pub fn new() -> Self {
        TagController {
            app: OnceLock::new(),
            run: Mutex::new(TagRun {
                status: TagStatus { state: "idle".into(), ..TagStatus::default() },
                queued: None,
            }),
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
        }
    }

    pub fn bind(&self, app: &Arc<App>) {
        let _ = self.app.set(Arc::downgrade(app));
    }

    pub fn status(&self, app: &App) -> TagStatus {
        let available = app.registry.capability_healthy(CAP_MEDIA_TAG);
        let r = self.run.lock().unwrap_or_else(|e| e.into_inner());
        TagStatus { available, queued: r.queued.is_some(), ..r.status.clone() }
    }

    pub fn running(&self) -> bool {
        let st = &self.run.lock().unwrap_or_else(|e| e.into_inner()).status.state;
        st == "running" || st == "stopping"
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Starts a visual tagging pass, or queues one follow-up behind the
    /// running one (`false` when queued). Clears any prior manual stop.
    pub fn request(&self, req: TagRequest) -> bool {
        let Some(app) = self.app.get().and_then(Weak::upgrade) else {
            return false;
        };
        self.cancel.store(false, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        {
            let mut r = self.run.lock().unwrap_or_else(|e| e.into_inner());
            if r.status.state == "running" || r.status.state == "stopping" {
                let merged = match r.queued.take() {
                    Some(prev) => TagRequest {
                        library_id: if prev.library_id == req.library_id { req.library_id } else { String::new() },
                        force: prev.force || req.force,
                    },
                    None => req,
                };
                r.queued = Some(merged);
                return false;
            }
            r.status = TagStatus {
                state: "running".into(),
                available: true,
                started_at: lain_core::now_unix(),
                ..TagStatus::default()
            };
        }
        publish(&app);
        let app_clone = app.clone();
        let spawned = std::thread::Builder::new().name("lain-tagger".into()).spawn(move || run_loop(app_clone, req));
        if let Err(e) = spawned {
            let mut r = self.run.lock().unwrap_or_else(|e| e.into_inner());
            r.status.state = "error".into();
            r.status.finished_at = lain_core::now_unix();
            r.status.error = e.to_string();
            drop(r);
            publish(&app);
        }
        true
    }

    /// Stops any active or queued tagging pass cleanly after the active chunk
    /// and frees the daemon's GPU memory.
    pub fn stop(&self, app: &App) -> TagStatus {
        self.cancel.store(true, Ordering::SeqCst);
        self.paused.store(true, Ordering::SeqCst);
        let was_running = {
            let mut r = self.run.lock().unwrap_or_else(|e| e.into_inner());
            r.queued = None;
            if r.status.state == "running" {
                r.status.state = "stopping".into();
                true
            } else {
                false
            }
        };
        if was_running {
            publish(app);
        } else if app.registry.capability_healthy(CAP_MEDIA_TAG) {
            let _ = app.registry.call_one(CAP_MEDIA_TAG, "unload", Value::Null);
        }
        self.status(app)
    }
}

fn publish(app: &App) {
    let st = app.tagger.status(app);
    app.events.publish(Scope::All, "tag-state", json!(st));
}

fn run_loop(app: Arc<App>, mut req: TagRequest) {
    loop {
        if app.stopping.load(Ordering::Relaxed) {
            let mut r = app.tagger.run.lock().unwrap_or_else(|e| e.into_inner());
            r.status.state = "idle".into();
            r.queued = None;
            return;
        }
        let outcome = run_once(&app, &req);
        let next = {
            let mut r = app.tagger.run.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(q) = r.queued.take()
                && !app.stopping.load(Ordering::Relaxed)
                && !app.tagger.cancelled()
            {
                r.status.state = "running".into();
                r.status.done = 0;
                r.status.total = 0;
                r.status.tagged = 0;
                r.status.skipped = 0;
                r.status.failed = 0;
                r.status.device.clear();
                r.status.error.clear();
                Some(q)
            } else {
                match outcome {
                    Ok(PassOutcome::Done) => {
                        r.status.state = "done".into();
                        r.status.finished_at = lain_core::now_unix();
                        r.status.current_library.clear();
                        r.status.current_model.clear();
                        r.status.device.clear();
                    }
                    Ok(PassOutcome::Stopped) => {
                        r.status.state = "stopped".into();
                        r.status.finished_at = lain_core::now_unix();
                        r.status.current_library.clear();
                        r.status.current_model.clear();
                        r.status.device.clear();
                    }
                    Err(e) => {
                        r.status.state = "error".into();
                        r.status.finished_at = lain_core::now_unix();
                        r.status.current_library.clear();
                        r.status.current_model.clear();
                        r.status.device.clear();
                        r.status.error = e.to_string();
                    }
                }
                None
            }
        };
        publish(&app);
        match next {
            Some(q) => req = q,
            None => return,
        }
    }
}

fn tagger_health_info(app: &App) -> Result<(String, String), Error> {
    let (v, _) = app.registry.call_one(CAP_MEDIA_TAG, "health", Value::Null)?;
    let tax = v["taxonomy_version"].as_str().filter(|s| !s.is_empty()).unwrap_or("v1").to_string();
    let device = v["device"].as_str().filter(|s| !s.is_empty() && *s != "none").unwrap_or("").to_string();
    Ok((tax, device))
}

fn run_once(app: &App, req: &TagRequest) -> Result<PassOutcome, Error> {
    let t0 = Instant::now();
    let (tax_ver, mut current_device) = tagger_health_info(app)?;
    let libs = app.libraries.list().map_err(|e| Error::internal(e.to_string()))?;

    let mut targets: BTreeMap<String, (String, &'static str)> = BTreeMap::new();
    for lib in &libs {
        if !req.library_id.is_empty() && lib.id != req.library_id {
            continue;
        }
        if let Some(model) = lib.tagger_model() {
            targets.insert(lib.id.clone(), (lib.name.clone(), model));
        }
    }

    if targets.is_empty() {
        tracing::info!(library_id = %req.library_id, "visual tagging pass skipped: no libraries have a tagger enabled");
        return Ok(PassOutcome::Done);
    }

    let (out, _) = app.registry.call_one(CAP_CATALOG_READ, "list", Value::Null)?;
    let items: Vec<CatalogItem> =
        serde_json::from_value(out).map_err(|_| Error::internal("catalog read returned a bad shape"))?;

    let before_unique = count_unique_genres(&app.store, &items, &targets);

    let mut pending: Vec<(CatalogItem, String, &'static str)> = Vec::new();
    let mut skipped: i64 = 0;

    for it in items {
        if it.missing || it.file_path.is_empty() {
            continue;
        }
        let Some((lib_name, model)) = targets.get(&it.library_id) else {
            continue;
        };
        if !req.force
            && let Some(stamp) = read_stamp(&app.store, &it.id)
            && stamp.model == *model
            && stamp.taxonomy_version == tax_ver
            && stamp.size == it.size
            && lain_metadata::store::get(&app.store, &it.id).is_some()
        {
            skipped += 1;
            continue;
        }
        pending.push((it, lib_name.clone(), *model));
    }

    // Order deterministically by library and title for predictable progress.
    pending.sort_by(|a, b| a.2.cmp(b.2).then(a.1.cmp(&b.1)).then(a.0.title.cmp(&b.0.title)));

    let total = pending.len() as i64;
    {
        let mut r = app.tagger.run.lock().unwrap_or_else(|e| e.into_inner());
        r.status.total = total;
        r.status.done = 0;
        r.status.tagged = 0;
        r.status.skipped = skipped;
        r.status.failed = 0;
        r.status.device = current_device.clone();
    }
    publish(app);

    tracing::info!(
        total,
        skipped,
        force = req.force,
        taxonomy = %tax_ver,
        unique_genres_before = before_unique,
        "visual tagging pass started"
    );

    let mut tagged: i64 = 0;
    let mut failed: i64 = 0;
    let mut done: i64 = 0;
    let mut last_lib = String::new();
    let mut last_model = String::new();
    let mut batch_supported = true;
    let mut stopped = false;

    let mut pos = 0usize;
    while pos < pending.len() {
        if app.stopping.load(Ordering::Relaxed) || app.tagger.cancelled() {
            stopped = true;
            break;
        }
        let lib_name = pending[pos].1.clone();
        let model = pending[pos].2;
        // On a cold daemon before we know whether CUDA or CPU will be used,
        // probe 1 item on large passes so CPU fallback stays snappy to stop.
        let batch_limit = if current_device == "cpu" {
            TAG_BATCH_SIZE_CPU
        } else if current_device.is_empty() && pending.len() > TAG_BATCH_SIZE_CUDA {
            1
        } else {
            TAG_BATCH_SIZE_CUDA
        };
        let mut end = pos + 1;
        while end < pending.len() && end - pos < batch_limit && pending[end].1 == lib_name && pending[end].2 == model {
            end += 1;
        }
        let chunk = &pending[pos..end];
        pos = end;

        if last_lib != lib_name || last_model != model {
            last_lib = lib_name.clone();
            last_model = model.to_string();
            let mut r = app.tagger.run.lock().unwrap_or_else(|e| e.into_inner());
            r.status.current_library = lib_name;
            r.status.current_model = model.to_string();
            drop(r);
            publish(app);
        }

        let batch_res = if batch_supported { Some(tag_chunk(app, chunk)) } else { None };
        match batch_res {
            Some(Ok((ok_n, fail_n, dev))) => {
                tagged += ok_n;
                failed += fail_n;
                done += chunk.len() as i64;
                if !dev.is_empty() {
                    current_device = dev;
                }
                {
                    let mut r = app.tagger.run.lock().unwrap_or_else(|e| e.into_inner());
                    r.status.done = done;
                    r.status.tagged = tagged;
                    r.status.failed = failed;
                    if !current_device.is_empty() {
                        r.status.device = current_device.clone();
                    }
                }
                publish(app);
            }
            Some(Err(e)) => {
                if e.code == "invalid-message" {
                    batch_supported = false;
                } else {
                    tracing::warn!(count = chunk.len(), model, err = %e, "visual tag batch failed; falling back to single items");
                }
                for (item, _, item_model) in chunk {
                    if app.stopping.load(Ordering::Relaxed) || app.tagger.cancelled() {
                        stopped = true;
                        break;
                    }
                    match tag_item_with_device(app, item, item_model) {
                        Ok((_, dev)) => {
                            tagged += 1;
                            if !dev.is_empty() && dev != "none" {
                                current_device = dev;
                            }
                        }
                        Err(err) => {
                            failed += 1;
                            tracing::warn!(item = %item.id, model = item_model, err = %err, "visual tag failed");
                        }
                    }
                    done += 1;
                    {
                        let mut r = app.tagger.run.lock().unwrap_or_else(|e| e.into_inner());
                        r.status.done = done;
                        r.status.tagged = tagged;
                        r.status.failed = failed;
                        if !current_device.is_empty() {
                            r.status.device = current_device.clone();
                        }
                    }
                    if done % 5 == 0 || done == total || current_device == "cpu" {
                        publish(app);
                    }
                }
            }
            None => {
                for (item, _, item_model) in chunk {
                    if app.stopping.load(Ordering::Relaxed) || app.tagger.cancelled() {
                        stopped = true;
                        break;
                    }
                    match tag_item_with_device(app, item, item_model) {
                        Ok((_, dev)) => {
                            tagged += 1;
                            if !dev.is_empty() && dev != "none" {
                                current_device = dev;
                            }
                        }
                        Err(err) => {
                            failed += 1;
                            tracing::warn!(item = %item.id, model = item_model, err = %err, "visual tag failed");
                        }
                    }
                    done += 1;
                    {
                        let mut r = app.tagger.run.lock().unwrap_or_else(|e| e.into_inner());
                        r.status.done = done;
                        r.status.tagged = tagged;
                        r.status.failed = failed;
                        if !current_device.is_empty() {
                            r.status.device = current_device.clone();
                        }
                    }
                    if done % 5 == 0 || done == total || current_device == "cpu" {
                        publish(app);
                    }
                }
            }
        }
    }

    // Release GPU VRAM promptly once the pass finishes or stops.
    let _ = app.registry.call_one(CAP_MEDIA_TAG, "unload", Value::Null);

    let all_items: Vec<CatalogItem> = app
        .registry
        .call_one(CAP_CATALOG_READ, "list", Value::Null)
        .ok()
        .and_then(|(v, _)| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let after_unique = count_unique_genres(&app.store, &all_items, &targets);
    if stopped {
        tracing::info!(
            total,
            done,
            tagged,
            skipped,
            failed,
            unique_genres_before = before_unique,
            unique_genres_after = after_unique,
            elapsed_secs = t0.elapsed().as_secs(),
            "visual tagging pass stopped"
        );
        return Ok(PassOutcome::Stopped);
    }
    tracing::info!(
        total,
        tagged,
        skipped,
        failed,
        unique_genres_before = before_unique,
        unique_genres_after = after_unique,
        elapsed_secs = t0.elapsed().as_secs(),
        "visual tagging pass done"
    );
    Ok(PassOutcome::Done)
}

fn count_unique_genres(
    store: &Store,
    items: &[CatalogItem],
    targets: &BTreeMap<String, (String, &'static str)>,
) -> usize {
    let mut uniq = BTreeSet::new();
    for it in items {
        if it.missing || !targets.contains_key(&it.library_id) {
            continue;
        }
        if let Some(e) = lain_metadata::store::get(store, &it.id) {
            for g in e.genres {
                let k = g.trim().to_lowercase();
                if !k.is_empty() {
                    uniq.insert(k);
                }
            }
        }
    }
    uniq.len()
}

/// Summary statistics for `lain tag --stats` (offline operator inspection).
#[derive(Debug, Clone, Serialize)]
pub struct TagStats {
    pub libraries: Vec<LibraryTagStats>,
    pub total_items: usize,
    pub items_with_genres: usize,
    pub unique_genres: usize,
    pub single_use_genres: usize,
    pub low_use_genres_le3: usize,
    pub top_genres: Vec<(String, usize)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryTagStats {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub tagger: String,
    pub items: usize,
    pub items_with_genres: usize,
    pub unique_genres: usize,
}

/// Computes genre distribution metrics across a stopped data dir's store.
pub fn stats(data_dir: &std::path::Path) -> Result<TagStats, String> {
    let store = Arc::new(Store::open(data_dir).map_err(|e| e.to_string())?);
    let roots = Arc::new(RwLock::new(Roots::load(data_dir)?));
    let libs = Libraries::new(store.clone(), roots).list().map_err(|e| e.to_string())?;
    let rows = store.read(|tx| tx.all(Bucket::Items)).map_err(|e| e.to_string())?;
    let items: Vec<CatalogItem> = rows
        .iter()
        .filter_map(|(_, v)| serde_json::from_slice::<CatalogItem>(v).ok())
        .filter(|it| !it.missing)
        .collect();

    let mut global_counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
    let mut by_lib_items: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_lib_tagged: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_lib_genres: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut items_with_genres = 0usize;

    for it in &items {
        *by_lib_items.entry(it.library_id.clone()).or_default() += 1;
        let Some(enr) = lain_metadata::store::get(&store, &it.id) else {
            continue;
        };
        if enr.genres.is_empty() {
            continue;
        }
        items_with_genres += 1;
        *by_lib_tagged.entry(it.library_id.clone()).or_default() += 1;
        let mut seen_item = BTreeSet::new();
        for g in enr.genres {
            let trimmed = g.trim();
            let key = trimmed.to_lowercase();
            if key.is_empty() || !seen_item.insert(key.clone()) {
                continue;
            }
            by_lib_genres.entry(it.library_id.clone()).or_default().insert(key.clone());
            let entry = global_counts.entry(key).or_insert_with(|| (trimmed.to_string(), 0));
            entry.1 += 1;
        }
    }

    let unique_genres = global_counts.len();
    let single_use = global_counts.values().filter(|(_, c)| *c == 1).count();
    let low_use = global_counts.values().filter(|(_, c)| *c <= 3).count();
    let mut top: Vec<(String, usize)> = global_counts.into_values().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top.truncate(40);

    let lib_stats = libs
        .into_iter()
        .map(|l| LibraryTagStats {
            items: *by_lib_items.get(&l.id).unwrap_or(&0),
            items_with_genres: *by_lib_tagged.get(&l.id).unwrap_or(&0),
            unique_genres: by_lib_genres.get(&l.id).map(|s| s.len()).unwrap_or(0),
            id: l.id,
            name: l.name,
            kind: l.kind,
            tagger: if l.tagger.is_empty() { "off".into() } else { l.tagger },
        })
        .collect();

    Ok(TagStats {
        libraries: lib_stats,
        total_items: items.len(),
        items_with_genres,
        unique_genres,
        single_use_genres: single_use,
        low_use_genres_le3: low_use,
        top_genres: top,
    })
}

/// Updates `Library.tagger` profiles on a stopped data dir by library id or name.
pub fn configure_profiles(
    data_dir: &std::path::Path,
    assignments: &[(String, String)],
) -> Result<Vec<Library>, String> {
    let store = Arc::new(Store::open(data_dir).map_err(|e| e.to_string())?);
    let roots = Arc::new(RwLock::new(Roots::load(data_dir)?));
    let libs = Libraries::new(store, roots);
    let all = libs.list().map_err(|e| e.to_string())?;
    let mut updated = Vec::new();
    for (target, profile) in assignments {
        let Some(lib) = all.iter().find(|l| l.id == *target || l.name.eq_ignore_ascii_case(target)) else {
            return Err(format!("unknown library {target}"));
        };
        let patch = lain_api::LibraryPatch { tagger: Some(profile.clone()), ..Default::default() };
        let saved = libs.update(&lib.id, &patch, "", &|_| true)?;
        updated.push(saved);
    }
    Ok(updated)
}
