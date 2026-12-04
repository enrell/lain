//! `lain-thumbnail-ffmpeg` (`lain.transform.thumbnail@1`): one still
//! frame per (file identity, time, width), cached on disk. It returns
//! a path, never bytes; the gateway streams the file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use lain_api::ThumbnailInfo;
use lain_core::Error;
use lain_probe::exec;
use serde::{Deserialize, Serialize};

pub const ID: &str = "lain-thumbnail-ffmpeg";
pub const CAP: &str = "lain.transform.thumbnail@1";

/// Concurrent ffmpeg processes: thumbnails are decoration and must not
/// starve playback or a scan.
const MAX_PARALLEL: usize = 2;
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub file_path: String,
    #[serde(default)]
    pub time_sec: f64,
    #[serde(default)]
    pub width: i64,
    /// The provider chooses the frame (`time_sec` is ignored): the first
    /// of a few places in the file that is a picture, not a flat card
    /// (see [`flatness`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pick: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Thumbnail {
    pub path: String,
    pub width: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cached: bool,
}

/// A storyboard: one picture holding small frames of a video at a fixed
/// interval, row by row. A seek bar shows the frame it points at by
/// cutting a tile out of it, so a preview costs nothing once the picture
/// is there, where a still per position costs an ffmpeg run each.
pub const TILE_WIDTH: i64 = 160;
pub const TILE_HEIGHT: i64 = 90;
pub const STORYBOARD_COLUMNS: i64 = 10;
/// Enough for a frame every 12 s of a 24 minute episode.
const STORYBOARD_TILES: i64 = 120;
/// The whole file is read once (keyframes only), so a long film on a slow
/// disk needs room.
const STORYBOARD_TIMEOUT: Duration = Duration::from_secs(240);

/// How a storyboard of a video of this length is laid out: tile `i`
/// (row-major) is the frame near `i * interval_sec`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryboardLayout {
    pub interval_sec: i64,
    pub count: i64,
    pub columns: i64,
    pub rows: i64,
    pub tile_width: i64,
    pub tile_height: i64,
}

/// `None` for a length that is unknown or too short to be worth a sheet.
pub fn storyboard_layout(duration_sec: f64) -> Option<StoryboardLayout> {
    if !duration_sec.is_finite() || duration_sec < 4.0 {
        return None;
    }
    let interval_sec = ((duration_sec / STORYBOARD_TILES as f64).ceil() as i64).max(2);
    let count = ((duration_sec / interval_sec as f64).ceil() as i64).clamp(1, STORYBOARD_TILES);
    let rows = (count + STORYBOARD_COLUMNS - 1) / STORYBOARD_COLUMNS;
    Some(StoryboardLayout {
        interval_sec,
        count,
        columns: STORYBOARD_COLUMNS,
        rows,
        tile_width: TILE_WIDTH,
        tile_height: TILE_HEIGHT,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoryboardRequest {
    pub file_path: String,
    pub duration_sec: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Storyboard {
    pub path: String,
    pub layout: StoryboardLayout,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cached: bool,
}

/// A comic archive: its cover is the read module's first page, scaled
/// by ffmpeg (Go's `extractCover`).
fn comic(path: &str) -> bool {
    !lain_read::archive::format(Path::new(path)).is_empty()
}

fn book(path: &str) -> bool {
    !lain_read::book::format(Path::new(path)).is_empty()
}

/// A file whose picture is a still, not a frame: a comic archive's
/// first page, a book's cover (D-308).
pub fn is_still_media(path: &str) -> bool {
    comic(path) || book(path)
}

fn still(path: &str) -> bool {
    is_still_media(path)
}

/// A still that came with the file, by the conventions downloaders and
/// media managers use: `<name>-poster.*` or `<name>-thumb.*` next to
/// it, or `.metadata/thumbs/thumbnail.jpg` (`banner.jpg`) in its
/// folder. A non-empty regular file, never a link out of the folder.
pub fn local_cover(media_file: &Path) -> Option<PathBuf> {
    let dir = media_file.parent()?;
    let mut names: Vec<PathBuf> = own_names(media_file)?.into_iter().map(|n| dir.join(n)).collect();
    let thumbs = dir.join(".metadata").join("thumbs");
    names.extend(FOLDER_STILLS.iter().map(|n| thumbs.join(n)));
    names.into_iter().find(|p| still_file(p))
}

/// Like [`local_cover`], but skips any sidecar JPEG that is black, white,
/// dominated by a single color, or flat.
pub fn usable_local_cover(media_file: &Path) -> Option<PathBuf> {
    let dir = media_file.parent()?;
    let mut names: Vec<PathBuf> = own_names(media_file)?.into_iter().map(|n| dir.join(n)).collect();
    let thumbs = dir.join(".metadata").join("thumbs");
    names.extend(FOLDER_STILLS.iter().map(|n| thumbs.join(n)));
    names.into_iter().find(|p| still_file(p) && sidecar_usable(p))
}

/// The picture of the file itself (D-284), for a slot that stands for that
/// one file (an episode's row, a continue card): `<name>-thumb.*` next to
/// it, never its `-poster` or the folder's `.metadata/thumbs/` still,
/// which beside an episode are its show's art (downloaders keep a show's
/// poster next to its first episode). `None` when there is none: the
/// file's frame (or a comic archive's cover page) is then its picture.
pub fn own_still(media_file: &Path) -> Option<PathBuf> {
    let dir = media_file.parent()?;
    let stem = media_file.file_stem()?.to_string_lossy();
    ["jpg", "jpeg", "png", "webp"].iter().map(|ext| dir.join(format!("{stem}-thumb.{ext}"))).find(|p| still_file(p))
}

/// Like [`own_still`], but skips any `-thumb` JPEG that is black, white,
/// dominated by a single color, or flat.
pub fn usable_own_still(media_file: &Path) -> Option<PathBuf> {
    let dir = media_file.parent()?;
    let stem = media_file.file_stem()?.to_string_lossy();
    ["jpg", "jpeg", "png", "webp"]
        .iter()
        .map(|ext| dir.join(format!("{stem}-thumb.{ext}")))
        .find(|p| still_file(p) && sidecar_usable(p))
}

/// A folder's stills, in `.metadata/thumbs/`, after the file's own.
const FOLDER_STILLS: [&str; 2] = ["thumbnail.jpg", "banner.jpg"];

/// The names a file's own still may have next to it, in the order they
/// are tried.
fn own_names(media_file: &Path) -> Option<Vec<String>> {
    let stem = media_file.file_stem()?.to_string_lossy();
    let mut names = Vec::new();
    for suffix in ["-poster", "-thumb"] {
        for ext in ["jpg", "jpeg", "png", "webp"] {
            names.push(format!("{stem}{suffix}.{ext}"));
        }
    }
    Some(names)
}

/// A non-empty regular file, never a link out of the folder.
fn still_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// The content type of a still by its first bytes: a downloader may
/// keep the `.jpg` name whatever the site served.
pub fn image_type(path: &Path) -> &'static str {
    use std::io::Read;
    let mut head = [0u8; 12];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    type_of(&head[..n])
}

fn type_of(head: &[u8]) -> &'static str {
    match head {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => "image/jpeg",
    }
}

pub const SOURCE_SIDECAR: &str = "sidecar";
pub const SOURCE_COVER: &str = "cover";
pub const SOURCE_FRAME: &str = "frame";
/// D-287: the file cannot be reached, so its title's art stands in.
pub const SOURCE_TITLE: &str = "title";

/// Whether a file is where the catalog says, as its folder's listing
/// shows it (D-287).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Listed, or not checked (no path).
    Here,
    /// The folder is listed but the file is not in it.
    FileGone,
    /// The folder itself cannot be listed (an unmounted disk).
    FolderGone,
}

/// What the thumbnail of each file is (D-282), in the order given: the
/// still that came with it (`local_cover`'s choice, with its aspect when
/// its header reads), else a comic archive's cover page, else a frame.
/// `None` for a file with no path (a root this machine does not map).
///
/// A folder is listed once for all its files instead of trying ten names
/// per file: a page of 500 episodes costs a listing per season folder,
/// which matters on a network share where every failed lookup is a round
/// trip. Headers not read before are read for `ASPECT_BUDGET` at most
/// (see `describe_within`).
pub fn describe(files: &[&Path]) -> Vec<Option<ThumbnailInfo>> {
    describe_within(files, ASPECT_BUDGET)
}

/// `describe`, reading stills' headers not already known for `budget` at
/// most: past it a still's aspect is left out (unknown, which a client
/// measures) and read on a later answer. The first page of a library of
/// posters on a cold spinning disk would otherwise wait a seek per poster.
pub fn describe_within(files: &[&Path], budget: Duration) -> Vec<Option<ThumbnailInfo>> {
    describe_presence_within(files, budget).into_iter().map(|(info, _)| info).collect()
}

/// `describe`, and whether each file is there (D-287), from the same
/// folder listings: a file that cannot be reached has no frame to cut,
/// so its thumbnail is its title's art (`title`) unless a still beside it
/// is still there.
pub fn describe_presence(files: &[&Path]) -> Vec<(Option<ThumbnailInfo>, Presence)> {
    describe_presence_within(files, ASPECT_BUDGET)
}

fn describe_presence_within(files: &[&Path], budget: Duration) -> Vec<(Option<ThumbnailInfo>, Presence)> {
    let until = std::time::Instant::now() + budget;
    let mut folders: HashMap<PathBuf, Folder> = HashMap::new();
    files
        .iter()
        .map(|file| {
            if file.as_os_str().is_empty() {
                return (None, Presence::Here);
            }
            let dir = file.parent().unwrap_or(Path::new(""));
            let folder = folders.entry(dir.to_path_buf()).or_insert_with(|| Folder::read(dir));
            let presence = match file.file_name() {
                _ if !folder.listed => Presence::FolderGone,
                Some(name) if !folder.names.contains(name.to_string_lossy().as_ref()) => Presence::FileGone,
                _ => Presence::Here,
            };
            let own = own_names(file)
                .unwrap_or_default()
                .into_iter()
                .filter(|n| folder.names.contains(n))
                .map(|n| dir.join(n))
                .find(|p| still_file(p) && cached_sidecar_usable(p) != Some(false));
            let folder_still = folder.still.as_ref().filter(|p| cached_sidecar_usable(p) != Some(false)).cloned();
            if let Some(still) = own.or(folder_still) {
                let info = ThumbnailInfo { source: SOURCE_SIDECAR.into(), aspect: aspect_until(&still, Some(until)) };
                return (Some(info), presence);
            }
            let source = if presence != Presence::Here {
                SOURCE_TITLE
            } else if lain_read::archive::format(file).is_empty() {
                SOURCE_FRAME
            } else {
                SOURCE_COVER
            };
            (Some(ThumbnailInfo { source: source.into(), aspect: None }), presence)
        })
        .collect()
}

/// One folder's listing: the names of its entries and its own still.
struct Folder {
    names: HashSet<String>,
    still: Option<PathBuf>,
    /// Whether the folder could be listed at all.
    listed: bool,
}

impl Folder {
    fn read(dir: &Path) -> Folder {
        let listing = std::fs::read_dir(dir);
        let listed = listing.is_ok();
        let names: HashSet<String> = listing
            .map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        let thumbs = dir.join(".metadata").join("thumbs");
        let still = if names.contains(".metadata") {
            FOLDER_STILLS.iter().map(|n| thumbs.join(n)).find(|p| still_file(p))
        } else {
            None
        };
        Folder { names, still, listed }
    }
}

/// How much of a still is read for its header: enough for a JPEG behind
/// a typical EXIF block; a larger one is read again up to the reader's
/// limit, once (see `ASPECTS`).
const ASPECT_HEAD: usize = 64 << 10;
/// Aspects kept in memory, keyed by path and checked against size and
/// time, so a replaced still is read again and an unchanged one never.
const ASPECTS_KEPT: usize = 8192;
/// How long one answer spends reading stills' headers it has not read
/// before (see `describe_within`).
pub const ASPECT_BUDGET: Duration = Duration::from_millis(150);

/// A still's size and time, which a replaced still changes.
type Stamp = (u64, Option<std::time::SystemTime>);
type Aspects = Mutex<HashMap<PathBuf, (Stamp, Option<f64>)>>;
type SidecarUsable = Mutex<HashMap<PathBuf, (Stamp, bool)>>;

fn aspects() -> &'static Aspects {
    static CACHE: std::sync::OnceLock<Aspects> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn sidecar_cache() -> &'static SidecarUsable {
    static CACHE: std::sync::OnceLock<SidecarUsable> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached_sidecar_usable(still: &Path) -> Option<bool> {
    let meta = std::fs::metadata(still).ok()?;
    let stamp: Stamp = (meta.len(), meta.modified().ok());
    let guard = sidecar_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.get(still).and_then(|(s, ok)| (*s == stamp).then_some(*ok))
}

/// Checks whether a sidecar picture (JPEG, WebP, PNG, GIF) is usable
/// (i.e. not black, white, 99% single-color, or flat), caching the verdict
/// by `(len, mtime)`.
pub fn sidecar_usable(still: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(still) else { return false };
    let stamp: Stamp = (meta.len(), meta.modified().ok());
    if let Some((s, ok)) = sidecar_cache().lock().unwrap_or_else(|e| e.into_inner()).get(still)
        && *s == stamp
    {
        return *ok;
    }
    let ok = !is_image_unusable(still);
    let mut cache = sidecar_cache().lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= ASPECTS_KEPT {
        cache.clear();
    }
    cache.insert(still.to_path_buf(), (stamp, ok));
    ok
}

/// A still's width over its height from its header, three decimals;
/// `None` when the header does not read.
pub fn aspect_of(still: &Path) -> Option<f64> {
    aspect_until(still, None)
}

/// `aspect_of`, but a header not read before is read only before `until`.
fn aspect_until(still: &Path, until: Option<std::time::Instant>) -> Option<f64> {
    let meta = std::fs::metadata(still).ok()?;
    let stamp: Stamp = (meta.len(), meta.modified().ok());
    if let Some((s, a)) = aspects().lock().unwrap_or_else(|e| e.into_inner()).get(still)
        && *s == stamp
    {
        return *a;
    }
    if until.is_some_and(|t| std::time::Instant::now() >= t) {
        return None;
    }
    let read = |limit: usize| -> Option<f64> {
        use std::io::Read;
        let mut head = Vec::with_capacity(limit.min(meta.len() as usize));
        std::fs::File::open(still).ok()?.take(limit as u64).read_to_end(&mut head).ok()?;
        let (w, h) = lain_read::image::dimensions(&head, type_of(&head));
        (w > 0 && h > 0).then(|| (f64::from(w) / f64::from(h) * 1000.0).round() / 1000.0)
    };
    let aspect = read(ASPECT_HEAD)
        .or_else(|| (meta.len() > ASPECT_HEAD as u64).then(|| read(lain_read::image::HEAD_BYTES)).flatten());
    let mut cache = aspects().lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= ASPECTS_KEPT {
        cache.clear();
    }
    cache.insert(still.to_path_buf(), (stamp, aspect));
    aspect
}

pub struct Generator {
    dir: PathBuf,
    slots: Mutex<usize>,
    freed: Condvar,
    init_err: Option<String>,
    /// Cached `pick` files already verified usable during this process.
    verified: Mutex<HashSet<PathBuf>>,
    /// Cached `pick` files already regenerated once during this process,
    /// avoiding repeated ffmpeg work on a genuinely uniform video.
    retried: Mutex<HashSet<PathBuf>>,
}

impl Generator {
    pub fn new(dir: &Path) -> Generator {
        let init_err =
            lain_store::ensure_private_dir(dir).err().map(|e| format!("thumbnail cache {}: {e}", dir.display()));
        Generator {
            dir: dir.to_path_buf(),
            slots: Mutex::new(0),
            freed: Condvar::new(),
            init_err,
            verified: Mutex::new(HashSet::new()),
            retried: Mutex::new(HashSet::new()),
        }
    }

    pub fn health(&self) -> Result<(), Error> {
        if let Some(e) = &self.init_err {
            return Err(Error::unavailable(e));
        }
        if exec::look_path("ffmpeg").is_none() {
            return Err(Error::unavailable("ffmpeg not found"));
        }
        if !self.dir.is_dir() {
            return Err(Error::unavailable(format!("thumbnail cache {} unusable", self.dir.display())));
        }
        Ok(())
    }

    /// Cache path for `(file_path, width, pick, time_sec)` when `file_path`
    /// can be stat'd.
    pub fn pick_cache_path(&self, file_path: &str, width: i64) -> Option<PathBuf> {
        let meta = std::fs::metadata(file_path).ok()?;
        let mtime = file_mtime(&meta);
        let width = if width <= 0 { 480 } else { width };
        let pick = !still(file_path);
        let place = if pick { "pick".to_string() } else { "0.0".to_string() };
        let key = crate::settings::sha256_hex(&format!("{file_path}|{mtime}|{}|{place}|{width}", meta.len()));
        Some(self.dir.join(format!("{key}.jpg")))
    }

    /// Whether a non-empty cached `pick` thumbnail already exists on disk.
    pub fn has_cached_pick(&self, file_path: &str, width: i64) -> bool {
        self.pick_cache_path(file_path, width).is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
    }

    /// Scans the thumbnail cache directory and removes cached `.jpg` frames
    /// (excluding `.sb.jpg` storyboards) that are predominantly one color,
    /// black, white, or otherwise flat. Returns `(checked, removed)`.
    pub fn purge_unusable_cache(&self) -> (usize, usize) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return (0, 0) };
        let mut checked = 0usize;
        let mut removed = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            if !name.ends_with(".jpg") || name.ends_with(".sb.jpg") {
                continue;
            }
            if !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0) {
                continue;
            }
            checked += 1;
            if self.verified.lock().unwrap_or_else(|e| e.into_inner()).contains(&path)
                || self.retried.lock().unwrap_or_else(|e| e.into_inner()).contains(&path)
            {
                continue;
            }
            if is_image_unusable(&path) {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            } else {
                self.verified.lock().unwrap_or_else(|e| e.into_inner()).insert(path);
            }
        }
        (checked, removed)
    }

    /// A still of `req.file_path`; width 0 means 480, a negative time 0.
    pub fn generate(&self, req: &Request) -> Result<Thumbnail, Error> {
        if req.file_path.is_empty() {
            return Err(Error::invalid("file_path required"));
        }
        let width = if req.width <= 0 { 480 } else { req.width };
        let at = if req.time_sec.is_finite() && req.time_sec > 0.0 { req.time_sec } else { 0.0 };
        let meta = std::fs::metadata(&req.file_path).map_err(|_| Error::unavailable("source file unavailable"))?;
        let mtime = file_mtime(&meta);
        // A comic's cover is its first page and a book's its cover,
        // whatever is asked.
        let pick = req.pick && !still(&req.file_path);
        let place = if pick { "pick".to_string() } else { format!("{at:.1}") };
        let key = crate::settings::sha256_hex(&format!("{}|{mtime}|{}|{place}|{width}", req.file_path, meta.len()));
        let out = self.dir.join(format!("{key}.jpg"));
        let cached = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.len() > 0);
        let hit = || Thumbnail { path: out.to_string_lossy().into_owned(), width, cached: true };
        if cached(&out) && self.cache_acceptable(&out, pick) {
            return Ok(hit());
        }
        let _slot = self.acquire();
        // Another request may have made it while this one waited.
        if cached(&out) && self.cache_acceptable(&out, pick) {
            return Ok(hit());
        }
        let made = Thumbnail { path: out.to_string_lossy().into_owned(), width, cached: false };
        if pick {
            if choose(&req.file_path, width, &out).is_ok() {
                self.mark_verified(&out);
                return Ok(made);
            }
            return match extract(&req.file_path, 0.0, width, &out, false) {
                Ok(_) => {
                    self.mark_verified(&out);
                    Ok(made)
                }
                Err(e) => Err(Error::unavailable(format!("ffmpeg: {e}"))),
            };
        }
        match extract(&req.file_path, at, width, &out, false) {
            Ok(_) => Ok(made),
            // A seek past the end yields nothing; the start always exists.
            Err(_) if at > 0.0 && extract(&req.file_path, 0.0, width, &out, false).is_ok() => Ok(made),
            Err(e) => Err(Error::unavailable(format!("ffmpeg: {e}"))),
        }
    }

    /// Validates a cached `pick` thumbnail once per process: if it is black,
    /// white, 99% single-color, or flat, deletes it so it regenerates.
    fn cache_acceptable(&self, out: &Path, pick: bool) -> bool {
        if !pick {
            return true;
        }
        if self.verified.lock().unwrap_or_else(|e| e.into_inner()).contains(out)
            || self.retried.lock().unwrap_or_else(|e| e.into_inner()).contains(out)
        {
            return true;
        }
        if is_jpeg_unusable(out) {
            self.retried.lock().unwrap_or_else(|e| e.into_inner()).insert(out.to_path_buf());
            let _ = std::fs::remove_file(out);
            return false;
        }
        self.verified.lock().unwrap_or_else(|e| e.into_inner()).insert(out.to_path_buf());
        true
    }

    fn mark_verified(&self, out: &Path) {
        self.verified.lock().unwrap_or_else(|e| e.into_inner()).insert(out.to_path_buf());
    }

    /// The storyboard of `req.file_path`, made once and kept (the key
    /// holds the file's size and time, so a replaced file gets a new one).
    pub fn storyboard(&self, req: &StoryboardRequest) -> Result<Storyboard, Error> {
        if req.file_path.is_empty() {
            return Err(Error::invalid("file_path required"));
        }
        if still(&req.file_path) {
            return Err(Error::invalid("not a video"));
        }
        let layout =
            storyboard_layout(req.duration_sec).ok_or_else(|| Error::invalid("duration unknown or too short"))?;
        let meta = std::fs::metadata(&req.file_path).map_err(|_| Error::unavailable("source file unavailable"))?;
        let mtime = file_mtime(&meta);
        let key = crate::settings::sha256_hex(&format!(
            "storyboard|{}|{mtime}|{}|{}|{}",
            req.file_path,
            meta.len(),
            layout.interval_sec,
            layout.count
        ));
        let out = self.dir.join(format!("{key}.sb.jpg"));
        let cached = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.len() > 0);
        let hit = |cached| Storyboard { path: out.to_string_lossy().into_owned(), layout, cached };
        if cached(&out) {
            return Ok(hit(true));
        }
        let _slot = self.acquire();
        if cached(&out) {
            return Ok(hit(true));
        }
        sheet(&req.file_path, &layout, &out).map_err(|e| Error::unavailable(format!("ffmpeg: {e}")))?;
        Ok(hit(false))
    }

    fn acquire(&self) -> Slot<'_> {
        let mut n = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= MAX_PARALLEL {
            n = self.freed.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
        Slot(self)
    }
}

struct Slot<'a>(&'a Generator);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut n = self.0.slots.lock().unwrap_or_else(|e| e.into_inner());
        *n = n.saturating_sub(1);
        self.0.freed.notify_one();
    }
}

fn file_mtime(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// The frame analysed for flatness: small, and sampled without blending
/// so a card's two colors stay two.
const PROBE_W: usize = 96;
const PROBE_H: usize = 54;
/// A frame is flat when this share of it is at most [`FLAT_COLORS`] colors.
const FLAT: f64 = 0.88;
const FLAT_COLORS: usize = 3;
/// How far (per channel) a pixel may be from a color and still be it:
/// room for compression noise and a soft edge.
const SAME_COLOR: i32 = 28;
/// Reject a frame when one single color dominates at least this share
/// (catches 99% solid/black/white frames even with a watermark or noise).
const DOMINANT_COLOR_MAX: f64 = 0.90;
const DOMINANT_COLOR_TOL: i32 = 20;
/// Reject a frame when at least this share of pixels is near-black or near-white.
const EXTREME_LUMA_MAX: f64 = 0.90;
const NEAR_BLACK_LUMA: i64 = 24;
const NEAR_WHITE_LUMA: i64 = 232;
/// Minimum luminance standard deviation required for contrast.
const MIN_LUMA_STDDEV: f64 = 10.0;
/// Number of keyframes inspected by FFmpeg's `thumbnail` filter when direct
/// seeks only hit flat/blank frames.
const THUMBNAIL_WINDOW: usize = 24;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct FrameMetrics {
    flatness: f64,
    dominant: f64,
    near_black: f64,
    near_white: f64,
    luma_stddev: f64,
    badness: f64,
    unusable: bool,
}

/// Finds the mean RGB of the most populated coarse (`>> 3`) color bucket.
fn most_common_color(pixels: &[[i32; 3]]) -> Option<[i32; 3]> {
    let mut seen: HashMap<[i32; 3], (usize, [i64; 3])> = HashMap::new();
    for p in pixels {
        let e = seen.entry([p[0] >> 3, p[1] >> 3, p[2] >> 3]).or_default();
        e.0 += 1;
        for c in 0..3 {
            e.1[c] += p[c] as i64;
        }
    }
    let (n, sum) = seen.into_values().max_by_key(|(n, _)| *n)?;
    Some([(sum[0] / n as i64) as i32, (sum[1] / n as i64) as i32, (sum[2] / n as i64) as i32])
}

/// Counts pixels matching the single most common coarse RGB cluster within `tol`.
fn dominant_color_share_with_tol(pixels: &[[i32; 3]], tol: i32) -> f64 {
    if pixels.is_empty() {
        return 0.0;
    }
    let Some(mean) = most_common_color(pixels) else { return 0.0 };
    let matched = pixels.iter().filter(|p| (0..3).all(|c| (p[c] - mean[c]).abs() <= tol)).count();
    matched as f64 / pixels.len() as f64
}

/// The share (0..=1) of an RGB24 frame covered by its three most common
/// colors. A black or white screen, a fade, a logo or a line of text on a
/// plain ground is nearly all of it; a scene is not.
pub fn flatness(rgb: &[u8]) -> f64 {
    let mut left: Vec<[i32; 3]> = rgb.as_chunks::<3>().0.iter().map(|p| p.map(i32::from)).collect();
    let total = left.len();
    if total == 0 {
        return 0.0;
    }
    for _ in 0..FLAT_COLORS {
        let Some(mean) = most_common_color(&left) else { break };
        left.retain(|p| (0..3).any(|c| (p[c] - mean[c]).abs() > SAME_COLOR));
    }
    (total - left.len()) as f64 / total as f64
}

/// Evaluates whether an RGB24 frame is dominated by a single color, black,
/// white, low-contrast fade, or flat title card.
fn analyze_frame(rgb: &[u8]) -> FrameMetrics {
    let pixels: Vec<[i32; 3]> = rgb.as_chunks::<3>().0.iter().map(|p| p.map(i32::from)).collect();
    let total = pixels.len();
    if total == 0 {
        return FrameMetrics { badness: 1.0, unusable: true, ..FrameMetrics::default() };
    }
    let flat = flatness(rgb);
    let dominant = dominant_color_share_with_tol(&pixels, DOMINANT_COLOR_TOL);
    let mut black = 0usize;
    let mut white = 0usize;
    let mut sum_y = 0i64;
    let mut sum_y2 = 0i64;
    for p in &pixels {
        let y = (77 * p[0] as i64 + 150 * p[1] as i64 + 29 * p[2] as i64) >> 8;
        if y <= NEAR_BLACK_LUMA {
            black += 1;
        }
        if y >= NEAR_WHITE_LUMA {
            white += 1;
        }
        sum_y += y;
        sum_y2 += y * y;
    }
    let n = total as f64;
    let near_black = black as f64 / n;
    let near_white = white as f64 / n;
    let mean_y = sum_y as f64 / n;
    let variance = ((sum_y2 as f64 / n) - mean_y * mean_y).max(0.0);
    let luma_stddev = variance.sqrt();
    let unusable = flat >= FLAT
        || dominant >= DOMINANT_COLOR_MAX
        || near_black >= EXTREME_LUMA_MAX
        || near_white >= EXTREME_LUMA_MAX
        || luma_stddev < MIN_LUMA_STDDEV;
    let badness = flat.max(dominant).max(near_black).max(near_white) - (luma_stddev.min(60.0) / 600.0);
    FrameMetrics { flatness: flat, dominant, near_black, near_white, luma_stddev, badness, unusable }
}

/// Whether an RGB24 probe buffer looks like a blank, black, white,
/// single-color-dominated, or flat card.
pub fn is_unusable_frame(rgb: &[u8]) -> bool {
    analyze_frame(rgb).unusable
}

fn sample_rgb(src_w: u32, src_h: u32, src: &[u8]) -> Vec<u8> {
    let (w, h) = (src_w as usize, src_h as usize);
    if w == 0 || h == 0 || src.len() < w * h * 3 {
        return Vec::new();
    }
    if w <= PROBE_W && h <= PROBE_H {
        return src[..w * h * 3].to_vec();
    }
    let mut out = Vec::with_capacity(PROBE_W * PROBE_H * 3);
    for y in 0..PROBE_H {
        let sy = y * h / PROBE_H;
        for x in 0..PROBE_W {
            let sx = x * w / PROBE_W;
            let idx = (sy * w + sx) * 3;
            out.extend_from_slice(&src[idx..idx + 3]);
        }
    }
    out
}

/// Decodes a non-JPEG (or fallback JPEG) image via ffmpeg to a 96x54 rgb24 probe.
fn decode_probe_via_ffmpeg(path: &Path) -> Option<Vec<u8>> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"]).arg(path);
    let small = format!("scale={PROBE_W}:{PROBE_H}:flags=neighbor");
    cmd.args(["-frames:v", "1", "-vf", &small, "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]);
    let o = exec::run(cmd, None, TIMEOUT).ok()?;
    (o.status.success() && o.stdout.len() == PROBE_W * PROBE_H * 3).then_some(o.stdout)
}

/// Decodes an image on disk (JPEG in pure Rust, or WebP/PNG/GIF via ffmpeg)
/// and checks whether it is unusable (99% one color, black, white, or flat).
pub fn is_image_unusable(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 12];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    if n < 4 {
        return false;
    }
    if head[..2] == [0xFF, 0xD8]
        && let Ok(bytes) = std::fs::read(path)
        && let Some((w, h, rgb)) = lain_read::image::decode_jpeg_rgb(&bytes)
    {
        let sampled = sample_rgb(w, h, &rgb);
        return !sampled.is_empty() && is_unusable_frame(&sampled);
    }
    let known_image = matches!(
        &head[..n],
        [0xFF, 0xD8, ..]
            | [0x89, b'P', b'N', b'G', ..]
            | [b'G', b'I', b'F', b'8', ..]
            | [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..]
    );
    if !known_image {
        return false;
    }
    decode_probe_via_ffmpeg(path).is_some_and(|rgb| is_unusable_frame(&rgb))
}

/// Decodes a cached JPEG on disk and checks whether it is unusable (99% one
/// color, black, white, or flat).
pub fn is_jpeg_unusable(path: &Path) -> bool {
    is_image_unusable(path)
}

/// Candidate seek positions spread across the usable body of a video,
/// skipping intros/credits first, clamped within `duration` when known.
fn pick_times_for_duration(duration: f64) -> Vec<f64> {
    if duration > 0.0 && duration.is_finite() {
        let max_t = (duration - 0.5).max(0.0);
        let mut out = Vec::new();
        for &f in &[0.20, 0.35, 0.50, 0.65, 0.12, 0.78, 0.27, 0.42, 0.57, 0.72, 0.06, 0.88] {
            let t = (f * duration).min(max_t);
            if !out.iter().any(|&prev: &f64| (prev - t).abs() < 0.5) {
                out.push(t);
            }
        }
        out
    } else {
        vec![15.0, 45.0, 120.0, 240.0, 5.0, 2.0, 0.5]
    }
}

fn pick_times(path: &str) -> (f64, Vec<f64>) {
    let duration =
        lain_probe::probe(lain_probe::binary(""), Path::new(path), TIMEOUT).map(|r| r.duration_sec()).unwrap_or(0.0);
    (duration, pick_times_for_duration(duration))
}

/// Writes to `out` the first frame that is not unusable (black, white,
/// single-color-dominated, flat), falling back to FFmpeg's `thumbnail` filter
/// over keyframes when direct seeks only hit flat frames, else keeping the
/// least bad candidate.
fn choose(path: &str, width: i64, out: &Path) -> Result<f64, String> {
    let (duration, times) = pick_times(path);
    let mut best: Option<(f64, f64, PathBuf)> = None;
    let mut consider = |metrics: FrameMetrics, at: f64, candidate: PathBuf| -> bool {
        let better = best.as_ref().is_none_or(|(b, _, _)| metrics.badness < *b);
        if better {
            if let Some((_, _, old)) = best.replace((metrics.badness, at, candidate)) {
                let _ = std::fs::remove_file(old);
            }
        } else {
            let _ = std::fs::remove_file(candidate);
        }
        !metrics.unusable
    };

    for (i, at) in times.into_iter().enumerate() {
        let candidate = out.with_extension(format!("pick{i}.jpg"));
        // Past the end, or unreadable there: the next place.
        let Ok(metrics) = extract_measured(path, at, width, &candidate) else { continue };
        if consider(metrics, at, candidate) {
            let (_, at, file) = best.unwrap();
            std::fs::rename(&file, out).map_err(|e| e.to_string())?;
            return Ok(at);
        }
    }

    // Stage 2: FFmpeg's histogram-centroid `thumbnail` filter over keyframes.
    let offsets: Vec<f64> = if duration > 4.0 { vec![duration * 0.15, duration * 0.50] } else { vec![0.0] };
    for (i, at) in offsets.into_iter().enumerate() {
        let candidate = out.with_extension(format!("thumb{i}.jpg"));
        let Ok(metrics) = extract_thumbnail_filter(path, at, width, &candidate) else { continue };
        if consider(metrics, at, candidate) {
            break;
        }
    }

    let (_, at, file) = best.ok_or("no frame")?;
    std::fs::rename(&file, out).map_err(|e| e.to_string())?;
    Ok(at)
}

fn measure_probe_output(stdout: &[u8], jpg: &Path) -> FrameMetrics {
    if stdout.len() == PROBE_W * PROBE_H * 3 {
        return analyze_frame(stdout);
    }
    if let Ok(bytes) = std::fs::read(jpg)
        && let Some((w, h, rgb)) = lain_read::image::decode_jpeg_rgb(&bytes)
    {
        let sampled = sample_rgb(w, h, &rgb);
        if !sampled.is_empty() {
            return analyze_frame(&sampled);
        }
    }
    FrameMetrics { badness: 1.0, unusable: true, ..FrameMetrics::default() }
}

fn extract_measured(path: &str, at: f64, width: i64, out: &Path) -> Result<FrameMetrics, String> {
    extract_inner(path, at, width, out, true)
}

/// Seeks before `-i` (keyframe-fast) and writes one JPEG atomically; a
/// comic archive's cover page or a book's cover is piped in instead.
fn extract(path: &str, at: f64, width: i64, out: &Path, measure: bool) -> Result<f64, String> {
    extract_inner(path, at, width, out, measure).map(|m| m.flatness)
}

fn extract_inner(path: &str, at: f64, width: i64, out: &Path, measure: bool) -> Result<FrameMetrics, String> {
    let tmp = out.with_extension("jpg.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut cmd = Command::new("ffmpeg");
    let stdin: Option<Box<dyn std::io::Read + Send>> = if comic(path) {
        let page = lain_read::archive::first_page(Path::new(path)).map_err(|e| e.to_string())?;
        cmd.args(["-hide_banner", "-loglevel", "error", "-i", "pipe:0"]);
        Some(Box::new(std::io::Cursor::new(page)))
    } else if book(path) {
        let (cover, _) = lain_read::book::shared().cover(Path::new(path)).map_err(|e| e.message)?;
        cmd.args(["-hide_banner", "-loglevel", "error", "-i", "pipe:0"]);
        Some(Box::new(std::io::Cursor::new(cover)))
    } else {
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-ss", &format!("{at:.3}"), "-i", path]);
        None
    };
    cmd.args(["-frames:v", "1", "-vf", &format!("scale={width}:-2"), "-q:v", "4", "-f", "image2", "-y"]).arg(&tmp);
    if measure {
        let small = format!("scale={PROBE_W}:{PROBE_H}:flags=neighbor");
        cmd.args(["-frames:v", "1", "-vf", &small, "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]);
    }
    let o = exec::run(cmd, stdin, TIMEOUT).map_err(|e| e.to_string())?;
    if !o.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(o.describe());
    }
    if !std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 0) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("no frame at {at:.1}s"));
    }
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())?;
    if measure { Ok(measure_probe_output(&o.stdout, out)) } else { Ok(FrameMetrics::default()) }
}

/// Runs FFmpeg's histogram-centroid `thumbnail` filter over keyframes starting
/// at `at`, outputting both the scaled JPEG and a small RGB24 probe frame.
fn extract_thumbnail_filter(path: &str, at: f64, width: i64, out: &Path) -> Result<FrameMetrics, String> {
    let tmp = out.with_extension("jpg.tmp");
    let _ = std::fs::remove_file(&tmp);
    let filter = format!(
        "[0:v]thumbnail=n={THUMBNAIL_WINDOW},split=2[a][b];[a]scale={width}:-2[out];[b]scale={PROBE_W}:{PROBE_H}:flags=neighbor[probe]"
    );
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-skip_frame", "nokey", "-ss", &format!("{at:.3}")]);
    cmd.args(["-i", path, "-filter_complex", &filter]);
    cmd.args(["-map", "[out]", "-frames:v", "1", "-q:v", "4", "-f", "image2", "-y"]).arg(&tmp);
    cmd.args(["-map", "[probe]", "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]);
    let o = exec::run(cmd, None, TIMEOUT).map_err(|e| e.to_string())?;
    if !o.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(o.describe());
    }
    if !std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 0) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("no thumbnail frame at {at:.1}s"));
    }
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())?;
    Ok(measure_probe_output(&o.stdout, out))
}

/// One ffmpeg run over the file: keyframes only (decoding every frame of
/// a film for 120 small pictures would take minutes), one frame per
/// interval, each fitted into a tile, tiled into one JPEG.
fn sheet(path: &str, layout: &StoryboardLayout, out: &Path) -> Result<(), String> {
    let tmp = out.with_extension("jpg.tmp");
    let _ = std::fs::remove_file(&tmp);
    let (w, h) = (layout.tile_width, layout.tile_height);
    let filter = format!(
        "fps=1/{}:round=down,scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black,tile={}x{}",
        layout.interval_sec, layout.columns, layout.rows
    );
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-skip_frame", "nokey", "-i", path]);
    cmd.args(["-an", "-sn", "-dn", "-vf", &filter, "-frames:v", "1", "-q:v", "5", "-f", "image2", "-y"]).arg(&tmp);
    let o = exec::run(cmd, None, STORYBOARD_TIMEOUT).map_err(|e| e.to_string())?;
    if !o.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(o.describe());
    }
    if !std::fs::metadata(&tmp).is_ok_and(|m| m.len() > 0) {
        let _ = std::fs::remove_file(&tmp);
        return Err("no storyboard produced".into());
    }
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storyboard_layouts() {
        assert_eq!(storyboard_layout(0.0), None);
        assert_eq!(storyboard_layout(f64::NAN), None);
        // A 24 minute episode: a frame every 12 s, 120 tiles in 12 rows.
        let ep = storyboard_layout(1440.0).unwrap();
        assert_eq!((ep.interval_sec, ep.count, ep.columns, ep.rows), (12, 120, 10, 12));
        // A short clip keeps the 2 s floor and a partial last row.
        let clip = storyboard_layout(45.0).unwrap();
        assert_eq!((clip.interval_sec, clip.count, clip.rows), (2, 23, 3));
        // A film never exceeds the tile budget.
        let film = storyboard_layout(7200.0).unwrap();
        assert_eq!((film.interval_sec, film.count), (60, 120));
        assert!(film.count * film.interval_sec >= 7200);
    }

    #[test]
    fn storyboard_of_a_video() {
        if lain_probe::exec::look_path("ffmpeg").is_none() {
            assert!(std::env::var("LAIN_REQUIRE_FFMPEG").is_err(), "LAIN_REQUIRE_FFMPEG is set but ffmpeg is missing");
            return;
        }
        let dir = lain_store::test_dir("storyboard");
        let video = dir.join("clip.mp4");
        let made = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=10:duration=30",
            ])
            .args(["-g", "10", "-pix_fmt", "yuv420p", "-y"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        let g = Generator::new(&dir.join("cache"));
        let req = StoryboardRequest { file_path: video.to_string_lossy().into_owned(), duration_sec: 30.0 };
        let first = g.storyboard(&req).unwrap();
        assert_eq!((first.layout.interval_sec, first.layout.count, first.layout.rows), (2, 15, 2));
        assert!(!first.cached && std::fs::metadata(&first.path).unwrap().len() > 1000);
        // JPEG, and as large as its tiles say.
        let bytes = std::fs::read(&first.path).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        assert!(g.storyboard(&req).unwrap().cached, "the second request reuses the file");
        assert_eq!(
            g.storyboard(&StoryboardRequest { duration_sec: 0.0, ..req.clone() }).unwrap_err().code,
            "invalid-message"
        );
    }

    #[test]
    fn flat_frames_are_told_from_pictures() {
        let px = PROBE_W * PROBE_H;
        let solid = |c: [u8; 3]| c.repeat(px);
        assert_eq!(flatness(&[]), 0.0);
        assert_eq!(flatness(&solid([0, 0, 0])), 1.0, "black");
        assert_eq!(flatness(&solid([255, 255, 255])), 1.0, "white");
        assert_eq!(flatness(&solid([200, 30, 30])), 1.0, "any one color");
        // A ground, a line of text on it and its shadow, with noise.
        let mut card = Vec::new();
        for i in 0..px {
            let n = (i % 7) as u8;
            card.extend(match i % 20 {
                0 | 1 => [20 + n, 20, 24],
                2 => [120, 120 + n, 120],
                _ => [240 + n, 236, 240],
            });
        }
        assert!(flatness(&card) >= FLAT, "a text card: {}", flatness(&card));
        // A scene: many colors, none of them most of the frame.
        let mut scene = Vec::new();
        for i in 0..px {
            let (x, y) = (i % PROBE_W, i / PROBE_W);
            scene.extend([(x * 255 / PROBE_W) as u8, (y * 255 / PROBE_H) as u8, ((x + y) % 256) as u8]);
        }
        assert!(flatness(&scene) < FLAT, "a scene: {}", flatness(&scene));
        assert!(!is_unusable_frame(&scene), "a scene is usable");
    }

    #[test]
    fn unusable_frames_catch_dominant_color_black_white_and_low_contrast() {
        let px = PROBE_W * PROBE_H;
        // 99% black with a 1% bright corner watermark.
        let mut black_wm = [0u8; 3].repeat(px);
        for p in black_wm.as_chunks_mut::<3>().0.iter_mut().take(px / 100) {
            *p = [230, 230, 230];
        }
        assert!(is_unusable_frame(&black_wm), "99% black + watermark");

        // 99% white with a 1% dark corner logo.
        let mut white_wm = [252u8; 3].repeat(px);
        for p in white_wm.as_chunks_mut::<3>().0.iter_mut().take(px / 100) {
            *p = [12, 12, 12];
        }
        assert!(is_unusable_frame(&white_wm), "99% white + logo");

        // 99% one mid-tone color with subtle noise (low contrast).
        let mut solid_tint = Vec::with_capacity(px * 3);
        for i in 0..px {
            let d = (i % 5) as u8;
            solid_tint.extend([30 + d, 90 + d, 140 + d]);
        }
        assert!(is_unusable_frame(&solid_tint), "uniform color with noise");
    }

    #[test]
    fn generator_regenerates_cached_black_and_white_thumbnails_and_purges_cache() {
        if lain_probe::exec::look_path("ffmpeg").is_none() || lain_probe::exec::look_path("ffprobe").is_none() {
            assert!(std::env::var("LAIN_REQUIRE_FFMPEG").is_err(), "LAIN_REQUIRE_FFMPEG is set but ffmpeg is missing");
            return;
        }
        let dir = lain_store::test_dir("thumb-regen");
        std::fs::create_dir_all(&dir).unwrap();
        // 15 s black, then 5 s test picture: primary 20%, 35%, 50%, 65% are all black,
        // so the extended seeks / thumbnail filter must recover the picture at >= 15 s.
        let video = dir.join("late.mp4");
        let made = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error"])
            .args(["-f", "lavfi", "-i", "color=black:size=320x180:rate=10:duration=15"])
            .args(["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=10:duration=5"])
            .args(["-filter_complex", "[0:v][1:v]concat=n=2:v=1", "-g", "10", "-pix_fmt", "yuv420p", "-y"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());

        let path = video.to_string_lossy().into_owned();
        let cache = dir.join("cache");
        let g = Generator::new(&cache);
        let req = Request { file_path: path.clone(), width: 96, pick: true, ..Default::default() };

        // Seed the cache with a 100% black JPEG at the exact `pick` cache key.
        let cached_path = g.pick_cache_path(&path, 96).unwrap();
        let black = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=black:size=96x54:d=1"])
            .args(["-frames:v", "1", "-f", "image2", "-y"])
            .arg(&cached_path)
            .status()
            .unwrap();
        assert!(black.success());
        assert!(is_jpeg_unusable(&cached_path));

        // Generating with `pick` detects the cached black JPEG and regenerates a real frame.
        let regen = g.generate(&req).unwrap();
        assert!(!regen.cached, "black cache entry must be regenerated");
        assert!(!is_jpeg_unusable(Path::new(&regen.path)), "regenerated thumbnail must be usable");

        // Also seed a white JPEG and a storyboard in the cache and test `purge_unusable_cache`.
        let white_jpg = cache.join("stale-white.jpg");
        let white = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=white:size=96x54:d=1"])
            .args(["-frames:v", "1", "-f", "image2", "-y"])
            .arg(&white_jpg)
            .status()
            .unwrap();
        assert!(white.success());
        let sb_jpg = cache.join("keep.sb.jpg");
        std::fs::copy(&white_jpg, &sb_jpg).unwrap();

        let (checked, removed) = g.purge_unusable_cache();
        assert_eq!(checked, 2);
        assert_eq!(removed, 1);
        assert!(!white_jpg.exists(), "stale white thumbnail was purged");
        assert!(Path::new(&regen.path).exists(), "good regenerated thumbnail was kept");
        assert!(sb_jpg.exists(), "storyboards are never purged");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_picked_frame_skips_a_flat_opening() {
        if lain_probe::exec::look_path("ffmpeg").is_none() || lain_probe::exec::look_path("ffprobe").is_none() {
            assert!(std::env::var("LAIN_REQUIRE_FFMPEG").is_err(), "LAIN_REQUIRE_FFMPEG is set but ffmpeg is missing");
            return;
        }
        let dir = lain_store::test_dir("thumb-pick");
        std::fs::create_dir_all(&dir).unwrap();
        // 9 s of black, then 11 s of a test picture: 20% and 35% are black.
        let video = dir.join("clip.mp4");
        let made = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error"])
            .args(["-f", "lavfi", "-i", "color=black:size=320x180:rate=10:duration=9"])
            .args(["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=10:duration=11"])
            .args(["-filter_complex", "[0:v][1:v]concat=n=2:v=1", "-g", "10", "-pix_fmt", "yuv420p", "-y"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(made.success());
        let path = video.to_string_lossy().into_owned();
        let out = dir.join("out.jpg");
        let at = choose(&path, 96, &out).unwrap();
        assert!(at >= 9.0, "picked {at}");
        assert_eq!(&std::fs::read(&out).unwrap()[..2], &[0xFF, 0xD8]);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 2, "no candidate is left behind: {left:?}");
        // Through the provider: its own cache entry, apart from a timed frame's.
        let g = Generator::new(&dir.join("cache"));
        let req = Request { file_path: path, width: 96, pick: true, ..Default::default() };
        let first = g.generate(&req).unwrap();
        assert!(!first.cached && g.generate(&req).unwrap().cached);
        assert_ne!(g.generate(&Request { pick: false, ..req }).unwrap().path, first.path);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn refuses_bad_input() {
        let dir = lain_store::test_dir("thumb-bad");
        let g = Generator::new(&dir.join("cache"));
        assert_eq!(g.generate(&Request::default()).unwrap_err().code, "invalid-message");
        let missing = Request { file_path: dir.join("nope.mkv").to_string_lossy().into_owned(), ..Default::default() };
        assert_eq!(g.generate(&missing).unwrap_err().msg, "source file unavailable");
        std::fs::write(dir.join("a.cbz"), b"zip").unwrap();
        let c = Request { file_path: dir.join("a.cbz").to_string_lossy().into_owned(), ..Default::default() };
        assert_eq!(g.generate(&c).unwrap_err().code, "dependency-unavailable", "a broken archive is no cover");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn comic_cover_is_the_first_page() {
        if lain_probe::exec::look_path("ffmpeg").is_none() {
            assert!(std::env::var("LAIN_REQUIRE_FFMPEG").is_err(), "LAIN_REQUIRE_FFMPEG is set but ffmpeg is missing");
            return;
        }
        let dir = lain_store::test_dir("thumb-comic");
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = lain_read::zip::Writer::new();
        w.add("01.png", &lain_read::image::test_png(40, 60), false);
        let cbz = dir.join("Vol 01.cbz");
        std::fs::write(&cbz, w.finish()).unwrap();
        let g = Generator::new(&dir.join("cache"));
        let t = g
            .generate(&Request { file_path: cbz.to_string_lossy().into_owned(), width: 32, ..Default::default() })
            .unwrap();
        let jpg = std::fs::read(&t.path).unwrap();
        assert_eq!(&jpg[..2], &[0xFF, 0xD8], "a JPEG");
        assert!(
            g.generate(&Request { file_path: cbz.to_string_lossy().into_owned(), width: 32, ..Default::default() })
                .unwrap()
                .cached
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_pdf_cover_is_its_first_page() {
        if lain_probe::exec::look_path("ffmpeg").is_none() {
            assert!(std::env::var("LAIN_REQUIRE_FFMPEG").is_err(), "LAIN_REQUIRE_FFMPEG is set but ffmpeg is missing");
            return;
        }
        let dir = lain_store::test_dir("thumb-book");
        std::fs::create_dir_all(&dir).unwrap();
        let content = b"0 0 1 rg 0 0 100 150 re f";
        let objs: [Vec<u8>; 3] = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 150] /Contents 4 0 R >>".to_vec(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offs = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offs.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(o);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        offs.push(pdf.len());
        pdf.extend_from_slice(format!("4 0 obj\n<< /Length {} >>\nstream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
        let x = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for o in offs {
            pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n").as_bytes());
        let path = dir.join("Book.pdf");
        std::fs::write(&path, pdf).unwrap();
        let g = Generator::new(&dir.join("cache"));
        let t = g
            .generate(&Request {
                file_path: path.to_string_lossy().into_owned(),
                width: 40,
                pick: true,
                ..Default::default()
            })
            .unwrap();
        let jpg = std::fs::read(&t.path).unwrap();
        assert_eq!(&jpg[..2], &[0xFF, 0xD8], "a JPEG");
        std::fs::remove_dir_all(dir).ok();
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    #[test]
    fn a_still_next_to_the_file_is_its_cover() {
        let dir = std::env::temp_dir().join(format!("lain-cover-{}", std::process::id()));
        let thumbs = dir.join(".metadata").join("thumbs");
        std::fs::create_dir_all(&thumbs).unwrap();
        let media = dir.join("item.mp4");
        assert_eq!(local_cover(&media), None);
        std::fs::write(thumbs.join("thumbnail.jpg"), b"").unwrap();
        assert_eq!(local_cover(&media), None, "an empty file is not a cover");
        std::fs::write(thumbs.join("banner.jpg"), b"jpg").unwrap();
        assert_eq!(local_cover(&media), Some(thumbs.join("banner.jpg")));
        std::fs::write(thumbs.join("thumbnail.jpg"), b"\x89PNG\r\n\x1a\n").unwrap();
        assert_eq!(local_cover(&media), Some(thumbs.join("thumbnail.jpg")));
        assert_eq!(image_type(&thumbs.join("thumbnail.jpg")), "image/png");
        // A poster named after the file comes first.
        std::fs::write(dir.join("item-poster.webp"), b"RIFF\x10\0\0\0WEBPVP8 ").unwrap();
        assert_eq!(local_cover(&media), Some(dir.join("item-poster.webp")));
        assert_eq!(image_type(&dir.join("item-poster.webp")), "image/webp");
        // The file's own picture is never a poster or the folder's still.
        assert_eq!(own_still(&media), None);
        std::fs::write(dir.join("item-thumb.png"), b"").unwrap();
        assert_eq!(own_still(&media), None, "an empty file is no still");
        std::fs::write(dir.join("item-thumb.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        assert_eq!(own_still(&media), Some(dir.join("item-thumb.png")));
        assert_eq!(local_cover(&media), Some(dir.join("item-poster.webp")), "the cover still prefers the poster");
        assert_eq!(image_type(&dir.join("missing.jpg")), "image/jpeg");
        std::fs::remove_dir_all(dir).ok();
    }

    fn info(source: &str, aspect: Option<f64>) -> Option<ThumbnailInfo> {
        Some(ThumbnailInfo { source: source.into(), aspect })
    }

    #[test]
    fn describe_tells_a_file_that_cannot_be_reached() {
        let dir = std::env::temp_dir().join(format!("lain-presence-{}", std::process::id()));
        let show = dir.join("Show");
        std::fs::create_dir_all(&show).unwrap();
        std::fs::write(show.join("Show 01.mkv"), b"media").unwrap();
        // A poster outlives its episode: the route still serves it.
        std::fs::write(show.join("Show 02-poster.png"), lain_read::image::test_png(600, 900)).unwrap();
        let files =
            [show.join("Show 01.mkv"), show.join("Show 02.mkv"), show.join("Show 03.mkv"), dir.join("Gone/Film.mp4")];
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        assert_eq!(
            describe_presence(&refs),
            vec![
                (info(SOURCE_FRAME, None), Presence::Here),
                (info(SOURCE_SIDECAR, Some(0.667)), Presence::FileGone),
                (info(SOURCE_TITLE, None), Presence::FileGone),
                (info(SOURCE_TITLE, None), Presence::FolderGone),
            ]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn describe_says_what_each_thumbnail_is() {
        let dir = std::env::temp_dir().join(format!("lain-describe-{}", std::process::id()));
        let show = dir.join("Show");
        let films = dir.join("Films");
        std::fs::create_dir_all(&show).unwrap();
        std::fs::create_dir_all(films.join(".metadata").join("thumbs")).unwrap();
        // A show's poster next to its first episode; the second has none.
        std::fs::write(show.join("Show 01-poster.png"), lain_read::image::test_png(600, 900)).unwrap();
        // A wide still under a `.jpg` name: the type is read, not assumed.
        std::fs::write(films.join("Wide-thumb.jpg"), lain_read::image::test_png(640, 360)).unwrap();
        // A still whose header does not read: a sidecar, shape unknown.
        std::fs::write(films.join("Odd-poster.jpg"), b"not a picture").unwrap();
        // An empty poster is no poster; the folder's still stands in.
        std::fs::write(films.join("Empty-poster.jpg"), b"").unwrap();
        std::fs::write(
            films.join(".metadata").join("thumbs").join("banner.jpg"),
            lain_read::image::test_png(1000, 185),
        )
        .unwrap();
        let files = [
            show.join("Show 01.mkv"),
            show.join("Show 02.mkv"),
            films.join("Wide.mp4"),
            films.join("Odd.mp4"),
            films.join("Empty.mp4"),
            show.join("Book v01.cbz"),
            PathBuf::new(),
        ];
        // The files are there: one that is not is told apart (D-287).
        for f in files.iter().filter(|f| !f.as_os_str().is_empty()) {
            std::fs::write(f, b"media").unwrap();
        }
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        let got = describe(&refs);
        assert_eq!(
            got,
            vec![
                info(SOURCE_SIDECAR, Some(0.667)),
                info(SOURCE_FRAME, None),
                info(SOURCE_SIDECAR, Some(1.778)),
                info(SOURCE_SIDECAR, None),
                info(SOURCE_SIDECAR, Some(5.405)),
                info(SOURCE_COVER, None),
                None,
            ]
        );
        // Each answer is the still the thumbnail route serves.
        for (file, want) in files.iter().zip(&got).take(5) {
            assert_eq!(
                local_cover(file).is_some(),
                want.as_ref().is_some_and(|i| i.source == SOURCE_SIDECAR),
                "{file:?}"
            );
        }
        // A replaced still is read again.
        std::fs::write(show.join("Show 01-poster.png"), lain_read::image::test_png(1280, 720)).unwrap();
        assert_eq!(aspect_of(&show.join("Show 01-poster.png")), Some(1.778));
        // Out of time, a header not read yet is left unknown, and read on a
        // later answer; one already read is still told.
        std::fs::write(show.join("Show 02-thumb.png"), lain_read::image::test_png(640, 360)).unwrap();
        let two = [show.join("Show 01.mkv"), show.join("Show 02.mkv")];
        let two: Vec<&Path> = two.iter().map(PathBuf::as_path).collect();
        assert_eq!(
            describe_within(&two, Duration::ZERO),
            vec![info(SOURCE_SIDECAR, Some(1.778)), info(SOURCE_SIDECAR, None)]
        );
        assert_eq!(describe(&two)[1], info(SOURCE_SIDECAR, Some(1.778)));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn usable_sidecars_skip_black_and_white_jpegs() {
        let dir = lain_store::test_dir("sidecar-usable");
        std::fs::create_dir_all(&dir).unwrap();
        let media = dir.join("Clip.mp4");
        std::fs::write(&media, b"media").unwrap();

        let black = vec![0u8; 32 * 18 * 3];
        let black_jpg = lain_read::image::test_jpeg_rgb(32, 18, &black);
        let poster = dir.join("Clip-poster.jpg");
        let thumb = dir.join("Clip-thumb.jpg");
        std::fs::write(&poster, &black_jpg).unwrap();
        std::fs::write(&thumb, &black_jpg).unwrap();

        assert_eq!(local_cover(&media), Some(poster.clone()));
        assert_eq!(usable_local_cover(&media), None, "black -poster and -thumb JPEGs must be skipped");
        assert_eq!(usable_own_still(&media), None, "black -thumb JPEG must be skipped");

        // Replace -thumb with a real multi-color scene JPEG: now it is accepted.
        let mut scene = Vec::with_capacity(32 * 18 * 3);
        for y in 0..18u32 {
            for x in 0..32u32 {
                scene.extend([(x * 8) as u8, (y * 14) as u8, ((x + y) * 5) as u8]);
            }
        }
        let scene_jpg = lain_read::image::test_jpeg_rgb(32, 18, &scene);
        std::fs::write(&thumb, &scene_jpg).unwrap();
        assert_eq!(usable_local_cover(&media), Some(thumb.clone()));
        assert_eq!(usable_own_still(&media), Some(thumb));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn usable_sidecars_skip_black_webp_and_png_named_as_jpg() {
        if lain_probe::exec::look_path("ffmpeg").is_none() {
            assert!(std::env::var("LAIN_REQUIRE_FFMPEG").is_err(), "LAIN_REQUIRE_FFMPEG is set but ffmpeg is missing");
            return;
        }
        let dir = lain_store::test_dir("sidecar-webp-png");
        let thumbs = dir.join(".metadata").join("thumbs");
        std::fs::create_dir_all(&thumbs).unwrap();
        let media = dir.join("Clip.mp4");
        std::fs::write(&media, b"media").unwrap();

        // A black WebP masquerading as `.metadata/thumbs/thumbnail.jpg`.
        let folder_thumb = thumbs.join("thumbnail.jpg");
        let made_webp = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=black:size=160x90:d=1"])
            .args(["-frames:v", "1", "-c:v", "libwebp", "-f", "webp", "-y"])
            .arg(&folder_thumb)
            .status()
            .unwrap();
        if made_webp.success() {
            assert_eq!(image_type(&folder_thumb), "image/webp");
            assert_eq!(local_cover(&media), Some(folder_thumb.clone()));
            assert_eq!(usable_local_cover(&media), None, "black WebP named .jpg must be skipped");
        }

        // A black PNG masquerading as `<name>-thumb.jpg`.
        let own_thumb = dir.join("Clip-thumb.jpg");
        let made_png = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=black:size=160x90:d=1"])
            .args(["-frames:v", "1", "-c:v", "png", "-f", "image2", "-y"])
            .arg(&own_thumb)
            .status()
            .unwrap();
        assert!(made_png.success());
        assert_eq!(image_type(&own_thumb), "image/png");
        assert_eq!(usable_own_still(&media), None, "black PNG named .jpg must be skipped");
        assert_eq!(usable_local_cover(&media), None);

        // Replace with a colorful PNG named `.jpg`: now accepted.
        let made_scene = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=160x90:d=1"])
            .args(["-frames:v", "1", "-c:v", "png", "-f", "image2", "-y"])
            .arg(&own_thumb)
            .status()
            .unwrap();
        assert!(made_scene.success());
        assert_eq!(usable_own_still(&media), Some(own_thumb.clone()));
        assert_eq!(usable_local_cover(&media), Some(own_thumb));
        std::fs::remove_dir_all(dir).ok();
    }
}
