//! The JSON shapes of lain's HTTP API (`/api/*`, D-169), shared by the
//! server crates and `lain-client` (D-179) so the wire is defined once.
//!
//! Field names, `omitempty` behavior and number types follow the Go
//! server's `internal/contracts`, because the web client and
//! lain-desktop read them. Decoding is tolerant: unknown fields are
//! ignored, except on [`Library`] and [`CatalogItem`], which keep them
//! in `extra` so stored records round-trip additive fields.
//!
//! Every type is plain owned data (no lifetimes, no generics), so a
//! foreign-language binding can mirror it field by field.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod lists;
mod social;
mod watch;
pub use lists::*;
pub use social::*;
pub use watch::*;
pub mod acquire;
pub mod downloads;

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Audience levels for libraries and accounts, ordered from least to most
/// permissive (D-295).
pub const AUDIENCE_EVERYONE: &str = "everyone";
pub const AUDIENCE_TEEN: &str = "teen";
pub const AUDIENCE_MATURE: &str = "mature";
pub const AUDIENCES: [&str; 3] = [AUDIENCE_EVERYONE, AUDIENCE_TEEN, AUDIENCE_MATURE];

/// Normalizes an audience level (`everyone`, `teen`, `mature`), or returns
/// `None` if unrecognized.
pub fn normalize_audience(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        AUDIENCE_EVERYONE => Some(AUDIENCE_EVERYONE),
        AUDIENCE_TEEN => Some(AUDIENCE_TEEN),
        AUDIENCE_MATURE => Some(AUDIENCE_MATURE),
        _ => None,
    }
}

/// Ordinal rank of a normalized audience level (`everyone` < `teen` < `mature`).
/// An unknown level ranks lowest; callers that read a stored value go
/// through `effective_*`, which fail closed on their own side.
pub fn audience_rank(audience: &str) -> u8 {
    match normalize_audience(audience) {
        Some(AUDIENCE_TEEN) => 1,
        Some(AUDIENCE_MATURE) => 2,
        Some(AUDIENCE_EVERYONE) | Some(_) | None => 0,
    }
}

fn is_default_audience(v: &str) -> bool {
    v.is_empty() || v == AUDIENCE_EVERYONE
}

fn is_default_max_audience(v: &str) -> bool {
    v.is_empty() || v == AUDIENCE_MATURE
}

fn deserialize_double_option<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Deserialize::deserialize(de).map(Some)
}

// ---- accounts ---------------------------------------------------------------

/// Per-user playback limits (D-042). Unset means unrestricted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_video_transcode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_audio_transcode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_remux: Option<bool>,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub max_bitrate_kbps: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub max_streams: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle_mode: String,
}

/// The avatar shown for an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Avatar {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mascot: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub version: i64,
}

/// What other people see of an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bio: String,
    #[serde(default)]
    pub avatar: Avatar,
}

/// An account as `/api/me`, `/api/users` and `/api/setup` answer it.
/// The server also sends `"pass_hash": null`, which this type drops.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub username: String,
    pub role: String,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub pwd_ver: u64,
    #[serde(default)]
    pub created_at: i64,
    /// D-071's one language, kept for older clients: since D-280 the
    /// subtitle language when one is set, else the audio language.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preferred_language: String,
    /// D-280: ISO 639-2; absent plays the file's default audio.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preferred_audio_language: String,
    /// D-280: ISO 639-2; absent when none is preferred.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preferred_subtitle_language: String,
    /// D-280: `always`, `forced` or `off`; absent is `auto`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preferred_subtitle_mode: String,
    #[serde(default)]
    pub playback: PlaybackPolicy,
    #[serde(default)]
    pub profile: Profile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub libraries: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "is_default_max_audience")]
    pub max_audience: String,
}

impl User {
    /// Effective audience ceiling (`"mature"` when unset). A stored value
    /// that is not a level fails closed: the account sees `everyone` only.
    pub fn effective_max_audience(&self) -> &'static str {
        if self.max_audience.is_empty() {
            AUDIENCE_MATURE
        } else {
            normalize_audience(&self.max_audience).unwrap_or(AUDIENCE_EVERYONE)
        }
    }
}

impl User {
    /// How this account wants tracks chosen. With none of the D-280
    /// fields (a server before D-280) `preferred_language` is both
    /// languages with subtitles on `auto`, which is D-071.
    pub fn track_preferences(&self) -> TrackPreferences {
        TrackPreferences::read(
            &self.preferred_language,
            &self.preferred_audio_language,
            &self.preferred_subtitle_language,
            &self.preferred_subtitle_mode,
        )
    }
}

/// The subtitle modes of D-280.
pub const SUBTITLE_MODES: [&str; 4] = ["auto", "always", "forced", "off"];

/// How a viewer wants audio and subtitle tracks chosen (D-280): the
/// resolved account values every player applies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackPreferences {
    /// ISO 639-2; empty plays the file's default audio.
    #[serde(default)]
    pub audio_language: String,
    /// ISO 639-2; empty when none is preferred.
    #[serde(default)]
    pub subtitle_language: String,
    /// `auto` (subtitles when the audio is not in the subtitle language),
    /// `always`, `forced` (forced tracks only) or `off`; empty is `auto`.
    #[serde(default)]
    pub subtitle_mode: String,
}

impl TrackPreferences {
    /// Reads an account's fields (D-280's wire and stored shape): a
    /// record without any of the three split fields is one written
    /// before D-280, and its one language is both; an empty mode is
    /// `auto`.
    pub fn read(language: &str, audio: &str, subtitle: &str, mode: &str) -> Self {
        if audio.is_empty() && subtitle.is_empty() && mode.is_empty() {
            return TrackPreferences::legacy(language);
        }
        TrackPreferences {
            audio_language: audio.to_string(),
            subtitle_language: subtitle.to_string(),
            subtitle_mode: if mode.is_empty() { "auto".into() } else { mode.to_string() },
        }
    }

    /// D-071's single language: audio in it, else subtitles in it.
    pub fn legacy(language: &str) -> Self {
        TrackPreferences {
            audio_language: language.to_string(),
            subtitle_language: language.to_string(),
            subtitle_mode: "auto".into(),
        }
    }

    /// Nothing to apply: the player's own defaults stand.
    pub fn is_empty(&self) -> bool {
        self.audio_language.is_empty()
            && self.subtitle_language.is_empty()
            && matches!(self.subtitle_mode.as_str(), "" | "auto")
    }

    /// The one language an older client understands (D-071): the
    /// subtitle language, the one the viewer reads, else the audio one.
    pub fn legacy_language(&self) -> &str {
        if self.subtitle_language.is_empty() { &self.audio_language } else { &self.subtitle_language }
    }
}

/// `PATCH /api/me/preferences` (D-071, D-280): only the fields present
/// apply. `preferred_language` (an older client) sets both languages;
/// the others then override it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreferencesPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_audio_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_subtitle_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_subtitle_mode: Option<String>,
}

impl PreferencesPatch {
    pub fn is_empty(&self) -> bool {
        self.preferred_language.is_none()
            && self.preferred_audio_language.is_none()
            && self.preferred_subtitle_language.is_none()
            && self.preferred_subtitle_mode.is_none()
    }
}

/// `PATCH /api/me/profile`: only the fields present apply; `mascot: ""`
/// clears the avatar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<String>,
}

/// `PATCH /api/users/{id}` (admin): any subset, applied in this order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback: Option<PlaybackPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_double_option")]
    pub libraries: Option<Option<Vec<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_audience: Option<String>,
}

/// `GET /health`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub status: String,
    pub version: String,
}

/// `GET /api/setup/status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStatus {
    pub setup_required: bool,
}

/// `POST /api/auth/login`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginReply {
    pub token: String,
}

impl std::fmt::Debug for LoginReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginReply { token: <redacted> }")
    }
}

/// `{"status": "ok"}` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReply {
    pub status: String,
}

/// `GET|PUT|DELETE /api/me/pin`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinState {
    pub set: bool,
}

/// `GET /api/profile/mascots`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mascots {
    pub mascots: Vec<String>,
}

// ---- libraries and roots ----------------------------------------------------

/// A configured media root.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub path: String,
    pub source: String,
    pub created_at: i64,
    /// D-156: hidden from everyone who has not unlocked it this session.
    #[serde(default, skip_serializing_if = "is_false")]
    pub private: bool,
    /// The user who made it private; always a member.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    /// Other users who may unlock it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// D-157: the named root it lives in, and its path inside that root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root_path: String,
    /// Responses only, on private libraries: whether this session has
    /// not unlocked it. Stored records never carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    /// The admin's order (1 first, `PUT /api/libraries/order`); 0, left
    /// out, for a library never ordered, which lists after the ordered
    /// ones by name.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub position: i64,
    #[serde(default, skip_serializing_if = "is_default_audience")]
    pub audience: String,
    /// D-302: metadata for its items comes from the files next to them
    /// (`.nfo`) only, never from a network provider ("Fetch metadata
    /// online" off). A private library always behaves so (D-268).
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_metadata: bool,
    /// Visual tagger profile: empty (`off`) or `joytag`. When enabled,
    /// keyframes are tagged by JoyTag into the standard taxonomy and replace
    /// raw metadata genres.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tagger: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Visual tagger profiles on a library.
pub const TAGGER_OFF: &str = "off";
pub const TAGGER_JOYTAG: &str = "joytag";
pub const TAGGER_HARUKA: &str = "haruka";
pub const TAGGERS: [&str; 3] = [TAGGER_OFF, TAGGER_JOYTAG, TAGGER_HARUKA];

/// Normalizes a library visual tagger profile (`off`/empty -> `""`, `joytag`,
/// `haruka`), or returns `None` if unrecognized.
pub fn normalize_tagger(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | TAGGER_OFF => Some(""),
        TAGGER_JOYTAG => Some(TAGGER_JOYTAG),
        TAGGER_HARUKA => Some(TAGGER_HARUKA),
        _ => None,
    }
}

impl Library {
    /// Effective audience level (`"everyone"` when unset). A stored value
    /// that is not a level fails closed: the library reads as `mature`.
    pub fn effective_audience(&self) -> &'static str {
        if self.audience.is_empty() {
            AUDIENCE_EVERYONE
        } else {
            normalize_audience(&self.audience).unwrap_or(AUDIENCE_MATURE)
        }
    }

    /// Resolved visual tagger model (`"joytag"` or `"haruka"`), or `None` when
    /// visual tagging is turned off for this library.
    pub fn tagger_model(&self) -> Option<&'static str> {
        match self.tagger.trim().to_ascii_lowercase().as_str() {
            "" | TAGGER_OFF => None,
            TAGGER_HARUKA => Some(TAGGER_HARUKA),
            _ => Some(TAGGER_JOYTAG),
        }
    }
}

impl Library {
    pub fn is_member(&self, user_id: &str) -> bool {
        self.owner == user_id || self.members.iter().any(|m| m == user_id)
    }
}

/// `POST /api/libraries` (admin): `path` alone, or `root` + `path`
/// inside it (D-157).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewLibrary {
    pub name: String,
    #[serde(rename = "type", default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root: String,
    /// `everyone`, `teen` or `mature`; left out, a new library is
    /// `mature` (D-299).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub audience: String,
}

/// `PATCH /api/libraries/{id}` (admin).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The library type (`auto`, `anime`, `movie`, `manga`, ...): which
    /// files the next scan reads.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// A new folder (absolute, or inside a mapped root). The id stays, so
    /// progress and overlays stay attached; the next scan reads the new
    /// folder and marks what is no longer found missing (D-068).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_metadata: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagger: Option<String>,
}

/// `PUT /api/libraries/order` (admin): every library id, first to last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryOrder {
    pub ids: Vec<String>,
}

/// `DELETE /api/users/{id}` (admin).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDeleted {
    pub status: String,
    /// Rows of the account removed from progress, lists and social.
    pub rows_removed: i64,
    /// Private libraries it owned, now owned by the admin who deleted it.
    #[serde(default)]
    pub libraries_reassigned: Vec<String>,
}

/// `DELETE /api/libraries/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryDeleted {
    pub status: String,
    pub items_removed: i64,
}

/// One named root of `GET /api/roots`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootView {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub available: bool,
}

/// `GET /api/roots` (admin): `lain.roots@1` as this machine maps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootsView {
    pub format: String,
    pub roots: Vec<RootView>,
}

// ---- catalog and progress ---------------------------------------------------

/// One catalog item: canonical identity plus provenance.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: String,
    pub library_id: String,
    pub kind: String,
    pub title: String,
    pub season: i64,
    pub episode: i64,
    pub year: i64,
    #[serde(default)]
    pub file_path: String,
    pub size: i64,
    pub confidence: f64,
    pub origin: String,
    pub provenance: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub missing: bool,
    /// D-157: `root` + `/`-separated `rel_path`. A rooted item stores no
    /// `file_path`: responses and exports fill it with this machine's
    /// resolution of the root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub root: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rel_path: String,
    /// D-282: what the item's thumbnail is, filled by the gateway on
    /// catalog and search answers and never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<ThumbnailInfo>,
    /// D-287: the file cannot be reached right now, filled by the gateway
    /// with `thumbnail` and never stored: `library` when its library's
    /// folder is missing or empty (an unmounted disk), `file` when the
    /// folder is there but the file is not. Empty when the file is there.
    /// `missing` is the scan's stored verdict; this is the live one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub offline: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `removal` on the item `DELETE /api/items/{id}` answers (D-301): what
/// the call did, so a client can say it instead of "deleted".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRemoval {
    /// The file was there and is gone; false when it was already gone.
    pub file: bool,
    /// Bytes this call released: the file and its sidecars. A file whose
    /// bytes another hard link still holds counts nothing.
    pub freed_bytes: i64,
    /// Subtitle sidecars and stills of the file, removed with it.
    pub sidecars: i64,
    /// Folders the deletion left empty, removed.
    pub folders: i64,
    /// Torrent copies of the file removed, their seeding stopped.
    pub downloads: i64,
    /// A monitored title will not fetch it again (`Monitored.skipped`).
    pub not_wanted: bool,
    /// Another hard link still holds the file's bytes.
    pub still_linked: bool,
}

/// `CatalogItem.offline` when the library's folder is not reachable.
pub const OFFLINE_LIBRARY: &str = "library";
/// `CatalogItem.offline` when only the file is gone.
pub const OFFLINE_FILE: &str = "file";

/// What `GET /api/items/{id}/thumbnail` serves without a time (D-269),
/// said before it is fetched (D-282): a client draws the card in its
/// final shape at once instead of measuring the picture first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ThumbnailInfo {
    /// `sidecar`: a still that came with the file (`<name>-poster.*`,
    /// `<name>-thumb.*`, `.metadata/thumbs/`); `cover`: a comic
    /// archive's cover page (the first upright page); `frame`: a frame
    /// the server cuts from the video; `title` (D-287): the file cannot
    /// be reached, so the route serves its title's art or a placeholder.
    pub source: String,
    /// Width over height, when the server read it from the picture's
    /// header (a sidecar); absent when unknown (a frame is the video's
    /// shape, which the catalog does not hold).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect: Option<f64>,
}

/// The paged envelope of catalog reads (default limit 50, cap 500).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CatalogPage {
    pub items: Vec<CatalogItem>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
    /// `title` when the page was asked for with `group=title` and honours
    /// it (D-283): `total`, `limit` and `offset` then count titles, and
    /// `items` holds every file of each title on the page, so a title is
    /// never split across pages. Absent on a page of files (an older
    /// server, or a catalog provider that does not group).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
}

/// `GET /api/catalog/{id}/episodes`: one title's files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Episodes {
    pub items: Vec<CatalogItem>,
}

/// One user's progress on one item. `updated_at` is the server's clock.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default)]
    pub item_id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub position_sec: f64,
    #[serde(default)]
    pub duration_sec: f64,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub updated_at: i64,
}

/// `PUT /api/items/{id}/progress`: the item and user come from the
/// route and the token; the time is the server's. Reading uses the same
/// record with `position_sec` as the 1-based page and `duration_sec` as
/// the page count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ProgressUpdate {
    pub position_sec: f64,
    pub duration_sec: f64,
    pub completed: bool,
}

// ---- read ---------------------------------------------------------------

/// The metadata an archive declares about itself (`ComicInfo.xml`).
/// Every field is optional; it decorates and never changes identity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComicInfo {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub series: String,
    /// The issue or chapter, may be `12.5`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub number: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub volume: i64,
    /// Issues in the series.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub count: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub year: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub writer: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub publisher: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub age_rating: String,
    /// `rtl` or `ltr` when the file declares it, else empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direction: String,
}

/// One page of a comic or manga archive.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComicPage {
    pub index: i64,
    pub mime: String,
    pub size: i64,
    pub width: i64,
    pub height: i64,
}

/// `GET /api/items/{id}/pages` (`lain.comic.pages@1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComicPages {
    pub kind: String,
    pub format: String,
    /// The archive's own declaration (`info.direction`), else `rtl`
    /// for manga and `ltr` for comics.
    pub direction: String,
    pub pages: Vec<ComicPage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<ComicInfo>,
}

// ---- books (D-303..D-308) ---------------------------------------------------

/// Characters in one virtual page of a reflowable book: reading
/// progress is stored in these pages (D-307), so every client shows the
/// same "page 12 of 340" whatever its screen.
pub const BOOK_PAGE_CHARS: i64 = 1024;

/// The book module's embedded-metadata provider id (D-308): local, like
/// `.nfo` files, and never online.
pub const BOOK_METADATA_ID: &str = "lain-metadata-book";

/// How characters are counted for [`BookChapter::chars`]: the version of
/// the rule, so a sanitizer change never moves a saved position silently.
pub const BOOK_COUNT_RULE: &str = "text@1";

/// `GET /api/items/{id}/book` (`lain.book.manifest@1`): what a book is
/// and how to read it. `layout` is `reflowable` (EPUB, and MOBI/AZW3
/// converted to EPUB: read chapter by chapter) or `pages` (PDF: read
/// page by page through `/api/items/{id}/pages`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookManifest {
    /// `epub`, `pdf`, `mobi` or `azw3`: the file's own format.
    pub format: String,
    pub layout: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub publisher: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
    /// As the book gives it (often `YYYY` or `YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub published: String,
    /// `ltr` or `rtl` (the spine's page progression).
    pub direction: String,
    /// Reflowable books: the reading order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chapters: Vec<BookChapter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toc: Vec<BookTocEntry>,
    /// Virtual pages of [`BOOK_PAGE_CHARS`] (reflowable) or real pages.
    pub pages: i64,
    /// [`BOOK_COUNT_RULE`] for reflowable books.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub count_rule: String,
    /// Conditions a reader may want to mention: `fonts-missing` (a PDF
    /// names fonts neither embedded nor installed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// One document of a reflowable book's reading order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookChapter {
    pub index: i64,
    /// Text characters, by [`BOOK_COUNT_RULE`].
    pub chars: i64,
    /// `false` for auxiliary documents the spine marks `linear="no"`.
    pub linear: bool,
}

/// A table of contents entry: a chapter and an anchor in it
/// (reflowable), or a page (`pages` layout, 0-based).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookTocEntry {
    pub title: String,
    /// The chapter index, or -1.
    pub chapter: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub anchor: String,
    /// The page index, or -1.
    pub page: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<BookTocEntry>,
}

// ---- server administration ------------------------------------------------

/// `GET /api/theme`: the web UI palette (`lain.ui.theme@1`), already
/// semantic `#rrggbb` roles. `source` is `default` or `omarchy`, `mode`
/// `dark` or `light`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Palette {
    pub source: String,
    pub mode: String,
    pub background: String,
    pub surface: String,
    pub surface_hover: String,
    pub surface_active: String,
    pub foreground: String,
    pub muted: String,
    pub line: String,
    pub accent: String,
    pub accent_hover: String,
    pub accent_foreground: String,
    pub danger: String,
    pub danger_foreground: String,
    pub success: String,
    pub warning: String,
}

/// One platform of `GET /api/admin/settings/integrations`. The secret
/// itself is never returned, only whether one is stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationPlatform {
    pub client_id: String,
    pub secret_set: bool,
    /// The OAuth redirect URL to register with the platform.
    pub callback_url: String,
}

/// `GET/PUT /api/admin/settings/integrations` (admin).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationsView {
    pub platforms: BTreeMap<String, IntegrationPlatform>,
}

/// The `PUT /api/admin/settings/integrations` body: absent fields keep
/// their value, and an empty secret keeps the stored one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationsUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anilist_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anilist_client_secret: Option<String>,
}

/// One subdirectory of `GET /api/browse`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowseDir {
    pub name: String,
    pub path: String,
}

/// `GET /api/browse` (admin): the library folder picker.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowseResult {
    pub path: String,
    pub parent: String,
    /// The path was auto-detected (no `path` asked).
    pub detected: bool,
    pub dirs: Vec<BrowseDir>,
}

/// One library root a scan could not read fully.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadableRoot {
    pub library_id: String,
    pub name: String,
    pub path: String,
    pub reason: String,
}

/// The counts of a scan (`lain.ingest.scan@1`). `missing` counts files
/// that vanished (marked, never deleted, D-068), `restored` files that
/// came back, `migrated` moves and renames that kept their id (D-019).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanStats {
    pub libraries: i64,
    pub candidates: i64,
    pub identified: i64,
    pub unidentified: i64,
    pub errors: i64,
    pub pruned: i64,
    pub missing: i64,
    pub restored: i64,
    pub migrated: i64,
    /// Always 0 since D-302: the scan no longer enriches; the count is
    /// `EnrichStatus.enriched`. Kept for older clients.
    pub enriched: i64,
    pub walk_errors: i64,
    /// The roots behind `walk_errors` and any inaccessible root, in
    /// library order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<UnreadableRoot>,
    #[serde(default)]
    pub dirs: i64,
    #[serde(default)]
    pub started_at: i64,
    #[serde(default)]
    pub finished_at: i64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Where a running scan is (`ScanStatus.progress`). `phase` is the
/// furthest step reached: `walk` (roots are being listed), `identify`
/// (`files_done` of `files`; `files` grows as roots finish their walk,
/// `libraries_walked` of `libraries`) or `commit` (`libraries_done` of
/// `libraries`). Metadata is not a scan phase (D-302): see
/// [`EnrichStatus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanProgress {
    pub phase: String,
    pub libraries: i64,
    pub libraries_walked: i64,
    pub libraries_done: i64,
    pub files: i64,
    pub files_done: i64,
}

/// The metadata pass (D-302), its own job beside the scan: a finished
/// scan starts it, `POST /api/library/enrich` asks for it. `state` is
/// `running`, `done` or `error`; `done` of `total` items without an
/// overlay were asked about so far, `enriched` of them got one.
/// `skipped`: items left out because no provider knew them last time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrichStatus {
    pub state: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub finished_at: i64,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub done: i64,
    #[serde(default)]
    pub enriched: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub skipped: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// `POST /api/library/enrich` (admin): `retry` asks again about the
/// items no provider knew last time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrichRequest {
    #[serde(default)]
    pub retry: bool,
}

/// Visual tagging pass (`GET /api/library/tag`): extracts keyframes from items
/// in tagger-enabled libraries and replaces raw genres with canonical model
/// tags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagStatus {
    pub state: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub available: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub queued: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub finished_at: i64,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub done: i64,
    #[serde(default)]
    pub tagged: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub skipped: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub failed: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_library: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// `POST /api/library/tag` (admin): optionally scope to one library and/or
/// re-tag items already stamped by the current model and taxonomy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRequest {
    #[serde(default)]
    pub library_id: String,
    #[serde(default)]
    pub force: bool,
}

/// `GET /api/library/scan`: `state` is `idle`, `running`, `done` or
/// `error`; `trigger` is `manual` or `watch`; `progress` is present
/// while the scan runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanStatus {
    pub state: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub finished_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<ScanStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<ScanProgress>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger: String,
    /// D-286: a manual scan asked for while this one runs; it starts by
    /// itself when this one ends.
    #[serde(default, skip_serializing_if = "is_false")]
    pub queued: bool,
    /// D-302: the metadata pass, absent until one has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrich: Option<EnrichStatus>,
}

// ---- metadata and sidecars --------------------------------------------------

/// The metadata overlay of one catalog item (`lain.metadata.enrich@1`).
/// Identity stays in the catalog; this only decorates it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enrichment {
    pub item_id: String,
    pub provider: String,
    pub remote_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub year: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub synopsis: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub poster: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cover: String,
    pub fetched_at: i64,
}

/// `GET /api/enrichments?ids=`: the overlays that exist, in id order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enrichments {
    pub items: Vec<Enrichment>,
}

/// One subtitle file next to an item's media file, addressed by
/// `index` (never by path). `language` is ISO 639-2/T, `und` when the
/// name carries none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sidecar {
    pub index: i64,
    pub name: String,
    pub language: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub forced: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hi: bool,
    pub format: String,
}

/// `GET /api/items/{id}/sidecars`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sidecars {
    pub sidecars: Vec<Sidecar>,
}

// ---- subtitle providers (lain.subtitle@1, D-137) ----------------------------

/// The OpenSubtitles.com provider kind.
pub const SUBTITLE_OPENSUBTITLES: &str = "opensubtitles";

/// One configured subtitle provider account. `api_key` and `password`
/// are credentials: stored server-side, carried in contract input,
/// never logged (`Debug` redacts them) and cleared by [`Self::public`].
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleProvider {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    /// Empty means the provider's public API.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub priority: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub last_check_at: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_error: String,
    #[serde(default)]
    pub created_at: i64,
}

impl SubtitleProvider {
    /// The client-safe view: credentials cleared.
    pub fn public(&self) -> SubtitleProvider {
        SubtitleProvider { api_key: String::new(), password: String::new(), ..self.clone() }
    }
}

impl std::fmt::Debug for SubtitleProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redact = |s: &str| if s.is_empty() { "" } else { "<redacted>" };
        f.debug_struct("SubtitleProvider")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("base_url", &self.base_url)
            .field("api_key", &redact(&self.api_key))
            .field("username", &self.username)
            .field("password", &redact(&self.password))
            .field("enabled", &self.enabled)
            .field("priority", &self.priority)
            .finish_non_exhaustive()
    }
}

/// One search (op `search`): by file hash and/or by title. Languages
/// are ISO 639-2/T codes (D-071's form).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleSearchInput {
    #[serde(default)]
    pub provider: SubtitleProvider,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub size: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub movie: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub year: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub season: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub episode: i64,
    #[serde(default)]
    pub languages: Vec<String>,
}

/// One subtitle a provider offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleCandidate {
    pub provider_id: String,
    pub file_id: String,
    /// ISO 639-2/T.
    pub language: String,
    /// The provider's tag when it carries a region (`pt-BR`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub release: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hash_match: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hi: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub forced: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub downloads: i64,
    /// The provider's own numbering, when given.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub season: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub episode: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleSearchOutput {
    pub candidates: Vec<SubtitleCandidate>,
}

/// A download link request (op `download`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleDownloadInput {
    #[serde(default)]
    pub provider: SubtitleProvider,
    #[serde(default)]
    pub file_id: String,
}

/// A short-lived link the core fetches (D-150: at most 5 MiB).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleDownloadOutput {
    pub link: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_name: String,
    /// Downloads left today; -1 = unknown.
    pub remaining: i64,
}

// ---- component jobs (lain.subtitle.translate@1, lain.acquire.extract@1) ------

/// A typed failure of a component job (`error` of [`TranslateJob`] and
/// [`ExtractJob`]): the app's own code and message, never a credential.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobError {
    pub code: String,
    pub msg: String,
}

/// Names one job of a component capability (ops `status` and `cancel`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRef {
    pub job: String,
}

/// The translation model a job uses (`lain.subtitle.translate@1`). The
/// key is a credential: carried in contract input only, never logged
/// (`Debug` redacts it) and never returned.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateModel {
    /// The app's provider kind (`ollama`, `openai`, `openrouter`, …).
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
}

impl std::fmt::Debug for TranslateModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TranslateModel")
            .field("kind", &self.kind)
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .field("api_key", &if self.api_key.is_empty() { "" } else { "<redacted>" })
            .finish()
    }
}

/// Op `start` of `lain.subtitle.translate@1`: translate one subtitle
/// file. Paths are absolute on the host both sides run on; the
/// component reads and writes the files, lain never sends their bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateStartInput {
    pub input: String,
    /// Empty: the app's default (`<stem>.<lang>.<ext>` next to `input`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    /// BCP 47 (`pt-BR`).
    pub target_language: String,
    /// `None`: the app's configured default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<TranslateModel>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub overwrite: bool,
}

/// One translation job. `state` is `queued`, `running`, `succeeded`,
/// `failed` or `cancelled` (terminal: the last three); `phase` is the
/// app's finer step and clients accept unknown phases. `done`/`total`
/// count cues (`total` 0 = not known yet).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateJob {
    pub job: String,
    /// The provider serving it; `status` and `cancel` go to this one.
    pub provider: String,
    pub state: String,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub target_language: String,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub finished_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JobError>,
}

/// Op `extract` of `lain.acquire.extract@1`: what a web page offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractInput {
    pub url: String,
}

/// One downloadable rendition found on a page. Stream URLs stay inside
/// the component (they are often signed and short-lived); a job names
/// what it wants by `format`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtractCandidate {
    pub id: String,
    /// `video` (with audio), `video-only` or `audio`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quality: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub width: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub height: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub codec: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub filesize: i64,
}

/// The answer of op `extract`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtractOutput {
    /// The page the extraction settled on.
    pub url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thumbnail: String,
    /// The app's content class (`anime-2d`, `live-action`, …).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content_class: String,
    pub candidates: Vec<ExtractCandidate>,
    /// Subtitle languages offered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<String>,
    /// The provider that answered.
    #[serde(default)]
    pub provider: String,
}

/// Op `enqueue`: download one page's media.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractEnqueueInput {
    pub url: String,
    /// The app's selection (`best`, a quality such as `1080p`); empty:
    /// its default.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub format: String,
    /// Absolute directory to download into (a library folder); empty:
    /// the app's own routing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_dir: String,
}

/// One download job. `state` is `queued`, `running`, `paused`,
/// `succeeded`, `failed` or `cancelled` (terminal: the last three).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractJob {
    pub job: String,
    pub provider: String,
    pub state: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The downloaded file, once known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_path: String,
    #[serde(default)]
    pub downloaded_bytes: i64,
    /// 0 = not known.
    #[serde(default)]
    pub total_bytes: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JobError>,
}

/// Another reading of who a release is (`Release.alternatives`, D-279):
/// the fields that name it, with `Release`'s meanings and zeros.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseIdentity {
    pub title: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub year: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub season: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<i64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub absolute: bool,
}

/// A parsed release name (`lain.release.parse@1`). Zero numbers mean
/// "not stated"; `episodes` lists every episode a pack covers and
/// `absolute` marks absolute numbering (anime with no season marker).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub episode_title: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub year: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub season: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<i64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub absolute: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub volume: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub chapter: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub season_pack: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resolution: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub codec: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub proper: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub repack: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub version: i64,
    /// Other identities the provider considered, best first, at most
    /// `MAX_RELEASE_ALTERNATIVES` (D-279). Advice for a caller that knows
    /// which titles it expects; a provider that has none omits them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<ReleaseIdentity>,
    /// The provider that produced the record.
    #[serde(default)]
    pub parser: String,
}

/// The most `Release.alternatives` a provider answers.
pub const MAX_RELEASE_ALTERNATIVES: usize = 5;

// ---- composition and modules ------------------------------------------------

/// A stable sorted view of one binding for inspection endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingView {
    pub capability: String,
    pub mode: String,
    pub providers: Vec<String>,
    pub generation: u64,
    /// D-285: what the job is, in one plain sentence; left out when
    /// neither the server nor a bound provider describes it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
}

/// One registered provider for operator surfaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub id: String,
    pub capabilities: Vec<String>,
    pub healthy: bool,
    /// One line the provider wants the operator to read (D-300), such as
    /// "a newer model is available"; empty when it has nothing to say.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notice: String,
}

/// A composition change or recovery action, kept for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryEvent {
    pub at: i64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub capability: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub generation: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// `GET /api/plugins` (admin).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginsView {
    pub composition: Vec<BindingView>,
    pub providers: Vec<String>,
    pub provider_info: Vec<ProviderInfo>,
    pub events: Vec<RegistryEvent>,
}

/// `POST /api/plugins/swap` (admin).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapRequest {
    pub capability: String,
    pub providers: Vec<String>,
    /// The generation the caller saw; a stale one answers 409.
    pub generation: u64,
}

/// The answer of a successful swap.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapReply {
    pub generation: u64,
    pub composition: Vec<BindingView>,
}

/// The answer of a successful withdraw.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawReply {
    pub composition: Vec<BindingView>,
}

/// One top-level client destination of a module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    pub id: String,
    pub label: String,
    /// The web client's route for it (other clients map the id).
    pub path: String,
}

/// What a module shows in each client.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSurfaces {
    #[serde(default)]
    pub destinations: Vec<Destination>,
    /// Settings section ids.
    #[serde(default)]
    pub settings: Vec<String>,
    /// Ctrl+K command ids.
    #[serde(default)]
    pub commands: Vec<String>,
}

/// One capability of a module as this server serves it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityView {
    pub capability: String,
    pub bound: bool,
    pub healthy: bool,
    pub providers: Vec<String>,
}

/// One module of `GET /api/modules` (D-154). `state` is `disabled`,
/// `unavailable`, `degraded` or `active`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleView {
    pub id: String,
    pub name: String,
    pub required: bool,
    pub enabled: bool,
    pub state: String,
    pub capabilities: Vec<CapabilityView>,
    pub routes: Vec<String>,
    pub library_kinds: Vec<String>,
    pub ui: UiSurfaces,
    pub components: Vec<String>,
}

/// `GET /api/modules`: `lain.modules@1`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModulesView {
    pub format: String,
    pub modules: Vec<ModuleView>,
}

// ---- errors and events ------------------------------------------------------

/// An error body: `{"error": msg}`, plus a stable `code` on typed
/// failures (`not-ported`, `module-disabled`, `stale-generation`, ...).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// The disabled module (`module-disabled`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub module: String,
    /// The current generation (`stale-generation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

/// The stable error code of routes lain-rs does not serve yet (501).
pub const CODE_NOT_PORTED: &str = "not-ported";
/// The stable error code of routes of a disabled module (404).
pub const CODE_MODULE_DISABLED: &str = "module-disabled";

/// `ready`, the first frame of `GET /api/events`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyEvent {
    pub server: String,
    pub version: String,
}

/// `module-state`: a module was enabled or disabled.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStateEvent {
    pub module: String,
    pub enabled: bool,
    pub state: String,
}

/// `library-changed`: `action` is `created`, `updated`, `deleted`,
/// `scanned` (a scan committed the library: the counts say what
/// changed) or `item-deleted` (`item_id`'s file was removed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryChangedEvent {
    pub library_id: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_removed: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item_id: String,
}

/// `scan-state` (everyone): a scan started, finished one library or
/// ended. `libraries_done`/`libraries` count the walked roots; `stats`
/// is present once the scan ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanStateEvent {
    pub state: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub trigger: String,
    pub libraries: i64,
    pub libraries_done: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<ScanStats>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// `progress-changed`: only the user it belongs to receives it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProgressChangedEvent {
    pub item_id: String,
    pub progress: Progress,
}

/// `plugin-changed` (admins): `action` is `installed`, `reloaded` or
/// `removed`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginChangedEvent {
    pub provider: String,
    pub action: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_round_trips() {
        let raw = r#"{"id":"e4622164393ba829","library_id":"lib-1","kind":"episode","title":"Frieren","season":0,"episode":1,"year":0,"file_path":"/m/a.mkv","size":0,"confidence":0.8799999999999999,"origin":"lain-identify-anime","provenance":"identify:lain-identify-anime","updated_at":1794173709}"#;
        let it: CatalogItem = serde_json::from_str(raw).unwrap();
        let back = serde_json::to_value(&it).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(raw).unwrap());
        let with_future: CatalogItem =
            serde_json::from_str(&raw.replace("}", r#","root":"anime","rel_path":"a.mkv"}"#)).unwrap();
        assert_eq!(with_future.root, "anime");
        assert_eq!(serde_json::to_value(&with_future).unwrap()["rel_path"], "a.mkv");
        let with_unknown: CatalogItem = serde_json::from_str(&raw.replace("}", r#","future":1}"#)).unwrap();
        assert_eq!(serde_json::to_value(&with_unknown).unwrap()["future"], 1);
    }

    #[test]
    fn library_locked_is_a_response_field() {
        let raw = r#"{"id":"lib-1","name":"A","type":"anime","path":"/m","source":"s","created_at":1,"private":true,"owner":"u","locked":true}"#;
        let lib: Library = serde_json::from_str(raw).unwrap();
        assert_eq!(lib.locked, Some(true));
        assert!(lib.extra.is_empty());
        let stored = Library { locked: None, ..lib };
        assert!(serde_json::to_value(&stored).unwrap().get("locked").is_none());
    }

    #[test]
    fn release_alternatives_are_additive() {
        let plain = r#"{"title":"Show","season":1,"episodes":[2],"parser":"lain-release-tokenizer"}"#;
        let r: Release = serde_json::from_str(plain).unwrap();
        assert!(r.alternatives.is_empty());
        assert_eq!(serde_json::to_value(&r).unwrap(), serde_json::from_str::<Value>(plain).unwrap());
        let with = r#"{"title":"Show 2","parser":"p","alternatives":[{"title":"Show","episodes":[2],"absolute":true},{"title":"Show","season":2}]}"#;
        let r: Release = serde_json::from_str(with).unwrap();
        assert_eq!(
            r.alternatives[0],
            ReleaseIdentity { title: "Show".into(), episodes: vec![2], absolute: true, ..Default::default() }
        );
        assert_eq!(r.alternatives[1].season, 2);
        assert_eq!(
            serde_json::to_value(&r).unwrap()["alternatives"][1],
            serde_json::json!({"title": "Show", "season": 2})
        );
    }

    #[test]
    fn login_reply_hides_the_token() {
        assert!(!format!("{:?}", LoginReply { token: "secret".into() }).contains("secret"));
    }
}
