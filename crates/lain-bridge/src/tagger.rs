//! `lain-metadata-tagger`: the local visual tagger daemon (`tools/tagger`,
//! JoyTag) behind `lain.media.tag@1`.
//!
//! Follows the same bridge pattern as [`crate::parser`]: the Python/ONNX daemon
//! runs under its own service unit and answers `GET /health`, `GET /taxonomy`,
//! `POST /tag`, `POST /tag-batch`, and `POST /unload` over a Unix socket
//! (`<data-dir>/tagger.sock`) or loopback TCP (`127.0.0.1:9378`). Media bytes
//! never cross the wire — only the media file's path and the requested model name.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use lain_core::{Error, Provider};

use crate::http1::{self, Endpoint, Request};

/// Provider id for the visual tagger bridge.
pub const ID: &str = "lain-metadata-tagger";

/// Capability served by visual tagger providers.
pub const CAP_MEDIA_TAG: &str = "lain.media.tag@1";

/// Loopback TCP default when no Unix socket is configured.
pub const DEFAULT_TCP: &str = "http://127.0.0.1:9378";

const HEALTH_TTL: Duration = Duration::from_secs(2);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(3);
/// Cold model download/load + multi-keyframe inference can take tens of seconds
/// on the first item after a model swap.
const TAG_TIMEOUT: Duration = Duration::from_secs(300);
/// A batch of up to 64 videos pipelined through the local daemon.
const TAG_BATCH_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_BATCH_ITEMS: usize = 64;

/// The visual tagger bridge.
pub struct Tagger {
    endpoint: Endpoint,
    health: Mutex<Option<(Instant, Result<(), Error>)>>,
}

impl Tagger {
    pub fn new(endpoint: Endpoint) -> Self {
        Tagger { endpoint, health: Mutex::new(None) }
    }

    /// Locates the daemon in the same order as `lain-release-model`: explicit
    /// `--tagger`, `LAIN_TAGGER_URL`, `LAIN_TAGGER_SOCKET`,
    /// `<data-dir>/tagger.sock` when present, else loopback TCP.
    pub fn locate(explicit: Option<&str>, data_dir: Option<&Path>) -> Result<Endpoint, String> {
        if let Some(u) = explicit.filter(|u| !u.trim().is_empty()) {
            return Endpoint::parse(u);
        }
        if let Ok(u) = std::env::var("LAIN_TAGGER_URL")
            && !u.trim().is_empty()
        {
            return Endpoint::parse(&u);
        }
        if let Ok(s) = std::env::var("LAIN_TAGGER_SOCKET")
            && !s.trim().is_empty()
        {
            return Ok(Endpoint::Unix(s.into()));
        }
        if let Some(d) = data_dir {
            let sock = d.join("tagger.sock");
            if cfg!(unix) && sock.exists() {
                return Ok(Endpoint::Unix(sock));
            }
        }
        Endpoint::parse(DEFAULT_TCP)
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    fn unavailable(msg: &str) -> Error {
        Error::unavailable(msg)
    }

    fn check_socket(&self) -> Result<(), Error> {
        if let Endpoint::Unix(p) = &self.endpoint
            && !p.exists()
        {
            return Err(Self::unavailable("tagger socket not found"));
        }
        Ok(())
    }

    fn fetch_health(&self) -> Result<Value, Error> {
        self.check_socket()?;
        let req = Request { timeout: HEALTH_TIMEOUT, max_body: 64 << 10, ..Request::new("GET", "/health") };
        let res = http1::send(&self.endpoint, &req).map_err(|_| Self::unavailable("tagger not answering"))?;
        if res.status != 200 {
            return Err(Self::unavailable("tagger unhealthy"));
        }
        match res.json() {
            Some(v) if v["status"] == "ok" && v["service"] == "lain-tagger" => Ok(v),
            _ => Err(Self::unavailable("tagger unhealthy")),
        }
    }
}

#[derive(Deserialize)]
struct TagInput {
    #[serde(default)]
    path: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    max_frames: Option<u32>,
    #[serde(default)]
    include_raw: bool,
}

#[derive(Deserialize)]
struct TagBatchInput {
    #[serde(default)]
    items: Vec<TagInput>,
    #[serde(default)]
    workers: Option<u32>,
    #[serde(default)]
    queue_size: Option<u32>,
}

impl Provider for Tagger {
    fn id(&self) -> &str {
        ID
    }

    fn capabilities(&self) -> Vec<String> {
        vec![CAP_MEDIA_TAG.into()]
    }

    fn health(&self) -> Result<(), Error> {
        let mut g = self.health.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, r)) = g.as_ref()
            && at.elapsed() < HEALTH_TTL
        {
            return r.clone();
        }
        let r = self.fetch_health().map(|_| ());
        *g = Some((Instant::now(), r.clone()));
        r
    }

    fn invoke(&self, cap: &str, op: &str, input: Value) -> Result<Value, Error> {
        if cap != CAP_MEDIA_TAG {
            return Err(Error::invalid(format!("unsupported cap {cap}")));
        }
        match op {
            "health" => self.fetch_health(),
            "taxonomy" => {
                self.check_socket()?;
                let req = Request { timeout: HEALTH_TIMEOUT, max_body: 256 << 10, ..Request::new("GET", "/taxonomy") };
                let res = http1::send(&self.endpoint, &req).map_err(|_| Self::unavailable("tagger not answering"))?;
                if res.status != 200 {
                    return Err(Self::unavailable("tagger taxonomy unavailable"));
                }
                res.json().ok_or_else(|| Self::unavailable("tagger sent bad json"))
            }
            "unload" => {
                self.check_socket()?;
                let req = Request { timeout: HEALTH_TIMEOUT, max_body: 64 << 10, ..Request::new("POST", "/unload") };
                let res = http1::send(&self.endpoint, &req).map_err(|_| Self::unavailable("tagger not answering"))?;
                if res.status != 200 {
                    return Err(Self::unavailable("tagger unload failed"));
                }
                res.json().ok_or_else(|| Self::unavailable("tagger sent bad json"))
            }
            "" | "tag" => {
                let i: TagInput =
                    serde_json::from_value(input).map_err(|e| Error::invalid(format!("TagInput required: {e}")))?;
                if i.path.trim().is_empty() {
                    return Err(Error::invalid("path is required"));
                }
                let model = if i.model.trim().is_empty() { "joytag" } else { i.model.trim() };
                if model != "joytag" && model != "haruka" {
                    return Err(Error::invalid(format!("unsupported tagger model {model}")));
                }
                self.check_socket()?;
                let mut body = json!({
                    "path": i.path,
                    "model": model,
                    "include_raw": i.include_raw,
                });
                if !i.title.trim().is_empty() {
                    body["title"] = json!(i.title.trim());
                }
                if let Some(n) = i.max_frames {
                    body["max_frames"] = json!(n.clamp(1, 16));
                }
                let req = Request {
                    json: Some(&body),
                    timeout: TAG_TIMEOUT,
                    max_body: 256 << 10,
                    ..Request::new("POST", "/tag")
                };
                let res = http1::send(&self.endpoint, &req).map_err(|_| Self::unavailable("tagger not answering"))?;
                if res.status == 404 {
                    let msg = res.json().and_then(|v| v["error"].as_str().map(str::to_string));
                    return Err(Error::not_found(msg.unwrap_or_else(|| "media path not found".into())));
                }
                if res.status == 400 {
                    let msg = res.json().and_then(|v| v["error"].as_str().map(str::to_string));
                    return Err(Error::invalid(msg.unwrap_or_else(|| "bad tag request".into())));
                }
                if res.status != 200 {
                    let msg = res.json().and_then(|v| v["error"].as_str().map(str::to_string));
                    return Err(Self::unavailable(&msg.unwrap_or_else(|| "tagger error".into())));
                }
                res.json().ok_or_else(|| Self::unavailable("tagger sent bad json"))
            }
            "tag_batch" => {
                let batch: TagBatchInput = serde_json::from_value(input)
                    .map_err(|e| Error::invalid(format!("TagBatchInput required: {e}")))?;
                if batch.items.is_empty() {
                    return Ok(json!({"results": [], "ms": 0, "gpu_ms": 0}));
                }
                if batch.items.len() > MAX_BATCH_ITEMS {
                    return Err(Error::invalid(format!("batch too large ({} > {MAX_BATCH_ITEMS})", batch.items.len())));
                }
                let mut payload_items = Vec::with_capacity(batch.items.len());
                for i in batch.items {
                    if i.path.trim().is_empty() {
                        return Err(Error::invalid("path is required"));
                    }
                    let model = if i.model.trim().is_empty() { "joytag" } else { i.model.trim() };
                    if model != "joytag" && model != "haruka" {
                        return Err(Error::invalid(format!("unsupported tagger model {model}")));
                    }
                    let mut entry = json!({
                        "path": i.path,
                        "model": model,
                        "include_raw": i.include_raw,
                    });
                    if !i.title.trim().is_empty() {
                        entry["title"] = json!(i.title.trim());
                    }
                    if let Some(n) = i.max_frames {
                        entry["max_frames"] = json!(n.clamp(1, 16));
                    }
                    payload_items.push(entry);
                }
                self.check_socket()?;
                let mut body = json!({ "items": payload_items });
                if let Some(w) = batch.workers {
                    body["workers"] = json!(w.clamp(1, 8));
                }
                if let Some(q) = batch.queue_size {
                    body["queue_size"] = json!(q.clamp(2, 16));
                }
                let req = Request {
                    json: Some(&body),
                    timeout: TAG_BATCH_TIMEOUT,
                    max_body: 2 << 20,
                    ..Request::new("POST", "/tag-batch")
                };
                let res = http1::send(&self.endpoint, &req).map_err(|_| Self::unavailable("tagger not answering"))?;
                if res.status == 400 {
                    let msg = res.json().and_then(|v| v["error"].as_str().map(str::to_string));
                    return Err(Error::invalid(msg.unwrap_or_else(|| "bad tag batch request".into())));
                }
                if res.status != 200 {
                    let msg = res.json().and_then(|v| v["error"].as_str().map(str::to_string));
                    return Err(Self::unavailable(&msg.unwrap_or_else(|| "tagger batch error".into())));
                }
                res.json().ok_or_else(|| Self::unavailable("tagger sent bad json"))
            }
            _ => Err(Error::invalid(format!("capability {cap} has no op {op}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_socket_is_unavailable_and_validates_inputs() {
        let t = Tagger::new(Endpoint::Unix("/nonexistent/lain-tagger.sock".into()));
        assert_eq!(t.health().unwrap_err().code, "dependency-unavailable");
        assert_eq!(t.invoke(CAP_MEDIA_TAG, "tag", json!({"path": ""})).unwrap_err().code, "invalid-message");
        assert_eq!(
            t.invoke(CAP_MEDIA_TAG, "tag", json!({"path": "/tmp/a.mp4", "model": "nope"})).unwrap_err().code,
            "invalid-message"
        );
        assert_eq!(
            t.invoke(CAP_MEDIA_TAG, "tag", json!({"path": "/tmp/a.mp4", "model": "joytag"})).unwrap_err().code,
            "dependency-unavailable"
        );
        assert_eq!(t.invoke("lain.x@1", "tag", json!({})).unwrap_err().code, "invalid-message");
        assert_eq!(t.invoke(CAP_MEDIA_TAG, "nope", json!({})).unwrap_err().code, "invalid-message");
        assert_eq!(t.invoke(CAP_MEDIA_TAG, "tag_batch", json!({"items": []})).unwrap()["results"], json!([]));
        assert_eq!(
            t.invoke(CAP_MEDIA_TAG, "tag_batch", json!({"items": [{"path": ""}]})).unwrap_err().code,
            "invalid-message"
        );
        assert_eq!(
            t.invoke(CAP_MEDIA_TAG, "tag_batch", json!({"items": [{"path": "/tmp/a.mp4", "model": "nope"}]}))
                .unwrap_err()
                .code,
            "invalid-message"
        );
        assert_eq!(
            t.invoke(CAP_MEDIA_TAG, "tag_batch", json!({"items": [{"path": "/tmp/a.mp4", "model": "joytag"}]}))
                .unwrap_err()
                .code,
            "dependency-unavailable"
        );
    }

    #[test]
    fn locate_prefers_explicit_then_env_then_socket_then_tcp() {
        assert_eq!(Tagger::locate(Some("unix:///tmp/t.sock"), None).unwrap(), Endpoint::Unix("/tmp/t.sock".into()));
        if std::env::var_os("LAIN_TAGGER_URL").is_none() && std::env::var_os("LAIN_TAGGER_SOCKET").is_none() {
            assert_eq!(Tagger::locate(None, None).unwrap(), Endpoint::Tcp("127.0.0.1:9378".into()));
        }
    }
}
