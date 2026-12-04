//! The server's state: store, auth secret, registry with its in-process
//! providers, the module set, the event bus and the component
//! provisioner. Everything a handler needs hangs off [`App`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use notify::{RecursiveMode, Watcher};
use serde_json::{Value, json};

use lain_auth::{Auth, Verified};
use lain_component::{Change as PluginChange, Provisioner};
use lain_core::modules::{self, ModuleSet};
use lain_core::{Binding, BindingMode, Composition, Registry};
use lain_store::Store;

use lain_admin::avatars::Avatars;
use lain_admin::backup::{self as backup_mod, CAP_BACKUP_CREATE};
use lain_admin::theme::{self as theme_mod, CAP_UI_THEME};
use lain_read::{CAP_COMIC_PAGES, ComicArchive};

use crate::catalog::{
    CAP_CATALOG_READ, CAP_CATALOG_WRITE, CAP_USER_PROGRESS, CATALOG_ID, Catalog, USERSTATE_ID, Userstate,
};
use crate::contracts::{CatalogItem, Library};
use crate::events::{EventBus, Scope, SubInfo};
use crate::libraries::Libraries;
use crate::privacy::{self, Unlocks};
use crate::roots::{self, Roots};
use lain_ingest::{ScanEvent, Scanner, SourceWatch};

/// The composition document version.
pub const COMPOSITION_VERSION: u32 = 12;

/// `Composition::upgrade` adds capabilities a saved document lacks, but
/// keeps the provider list of the ones it has (an operator's override).
/// A provider the defaults gained for an existing capability is placed
/// here, once, when the document is older than the version that
/// introduced it: version 9 put the import identifier (D-267) first,
/// version 10 the sidecar identifier right after it (a file's own
/// `.metadata/meta.toml` outranks what its name suggests), version 11
/// the book identifier (D-306) before the comic one, so an ebook never
/// reaches the anime parser, and the book metadata provider (D-308)
/// after `.nfo`.
/// An operator who removes one afterwards keeps it removed, since the
/// document is then saved at the new version.
fn adopt_new_providers(saved: &mut Composition, from: u32) {
    use crate::integration::IDENTIFY_ID;
    use lain_ingest::SIDECAR_ID;
    if from < 11 {
        // The book module's embedded metadata (D-308), right after `.nfo`.
        for cap in [lain_metadata::CAP_METADATA_SEARCH, lain_metadata::CAP_METADATA_RESOLVE] {
            if let Some(m) = saved.bindings.get_mut(cap)
                && !m.providers.iter().any(|p| p == lain_metadata::BOOK_ID)
            {
                let at = m.providers.iter().position(|p| p == lain_metadata::NFO_ID).map_or(0, |i| i + 1);
                m.providers.insert(at, lain_metadata::BOOK_ID.to_string());
                tracing::info!(provider = lain_metadata::BOOK_ID, capability = cap, "new default provider adopted");
            }
        }
    }
    let Some(b) = saved.bindings.get_mut(lain_identify::CAP_MEDIA_IDENTIFY) else { return };
    if from < 9 && !b.providers.iter().any(|p| p == IDENTIFY_ID) {
        b.providers.insert(0, IDENTIFY_ID.to_string());
        tracing::info!(provider = IDENTIFY_ID, "new default provider adopted");
    }
    if from < 10 && !b.providers.iter().any(|p| p == SIDECAR_ID) {
        let at = b.providers.iter().position(|p| p == IDENTIFY_ID).map_or(0, |i| i + 1);
        b.providers.insert(at, SIDECAR_ID.to_string());
        tracing::info!(provider = SIDECAR_ID, "new default provider adopted");
    }
    if from < 11 && !b.providers.iter().any(|p| p == lain_identify::BOOK_ID) {
        let at = b
            .providers
            .iter()
            .position(|p| p == lain_identify::COMIC_ID || p == lain_identify::ANIME_ID)
            .unwrap_or(b.providers.len());
        b.providers.insert(at, lain_identify::BOOK_ID.to_string());
        tracing::info!(provider = lain_identify::BOOK_ID, "new default provider adopted");
    }
}

/// Providers that only ever run as components, so a binding may name
/// them before their manifest is installed (unregistered, they are
/// skipped; a capability with none answers `dependency-unavailable`):
/// the bridges of `lain-bridge` (`lain component install`, P4). Every
/// built-in provider runs in-process (D-236).
pub const COMPONENT_SERVED: &[&str] =
    &[lain_bridge::parser::MODEL_ID, lain_bridge::animesubs::ID, lain_bridge::anything::ID, lain_bridge::tagger::ID];

/// The default composition: everything the Rust server serves
/// in-process (catalog, userstate, catalog population, identification,
/// metadata with its network providers, subtitle providers, theme,
/// backup, comic pages).
pub fn default_composition() -> Composition {
    use lain_identify::{ANIME_ID, BOOK_ID, CAP_MEDIA_IDENTIFY, CAP_RELEASE_PARSE, COMIC_ID, GENERIC_ID, TOKENIZER_ID};
    use lain_metadata::{CAP_METADATA_ENRICH, CAP_METADATA_RESOLVE, CAP_METADATA_SEARCH, DEFAULT_PROVIDERS, ENRICH_ID};
    let mut bindings = BTreeMap::new();
    let one = |id: &str| Binding::new(BindingMode::ExactlyOne, &[id]);
    bindings.insert(CAP_CATALOG_READ.into(), one(CATALOG_ID));
    bindings.insert(CAP_CATALOG_WRITE.into(), one(CATALOG_ID));
    bindings.insert(CAP_USER_PROGRESS.into(), one(USERSTATE_ID));
    bindings.insert(lain_ingest::CAP_SOURCE_ENUMERATE.into(), one(lain_ingest::SOURCE_ID));
    bindings.insert(lain_ingest::CAP_INGEST_SCAN.into(), one(lain_ingest::INGEST_ID));
    bindings.insert(lain_ingest::CAP_SOURCE_WATCH.into(), one(lain_ingest::WATCH_ID));
    bindings.insert(
        CAP_MEDIA_IDENTIFY.into(),
        Binding::new(
            BindingMode::OrderedMany,
            &[crate::integration::IDENTIFY_ID, lain_ingest::SIDECAR_ID, BOOK_ID, COMIC_ID, ANIME_ID, GENERIC_ID],
        ),
    );
    // The lain-parser model (D-225) answers first when its component is
    // installed and healthy; the tokenizer answers whenever it declines.
    bindings.insert(
        CAP_RELEASE_PARSE.into(),
        Binding::new(BindingMode::OrderedMany, &[lain_bridge::parser::MODEL_ID, TOKENIZER_ID]),
    );
    bindings.insert(CAP_METADATA_SEARCH.into(), Binding::new(BindingMode::MergeMany, DEFAULT_PROVIDERS));
    bindings.insert(CAP_METADATA_RESOLVE.into(), Binding::new(BindingMode::MergeMany, DEFAULT_PROVIDERS));
    bindings.insert(CAP_METADATA_ENRICH.into(), one(ENRICH_ID));
    bindings.insert(CAP_UI_THEME.into(), one(theme_mod::PROVIDER_ID));
    bindings.insert(CAP_BACKUP_CREATE.into(), one(backup_mod::PROVIDER_ID));
    bindings.insert(CAP_COMIC_PAGES.into(), one(lain_read::PROVIDER_ID));
    bindings.insert(lain_read::book::CAP_BOOK_MANIFEST.into(), one(lain_read::book::PROVIDER_ID));
    // The watch module's in-process providers (D-190).
    for (cap, b) in lain_watch::Watch::bindings() {
        bindings.insert(cap.into(), b);
    }
    // The lists and social modules' in-process providers.
    for (cap, b) in lain_lists::bindings().into_iter().chain(lain_social::bindings()) {
        bindings.insert(cap.into(), b);
    }
    bindings.insert(
        lain_subtitle::CAP_SUBTITLE.into(),
        Binding::new(BindingMode::OrderedMany, &[lain_subtitle::OPENSUBTITLES_ID]),
    );
    // The acquire module's Torznab/Newznab indexer client.
    bindings.insert(
        lain_api::acquire::CAP_INDEXER.into(),
        Binding::new(BindingMode::OrderedMany, &[lain_acquire::TORZNAB_ID]),
    );
    // P4 components (D-228, D-230): bound before they are installed, so
    // installing the manifest is all it takes.
    bindings.insert(
        lain_bridge::animesubs::CAP_SUBTITLE_TRANSLATE.into(),
        Binding::new(BindingMode::OrderedMany, &[lain_bridge::animesubs::ID]),
    );
    bindings.insert(
        lain_bridge::anything::CAP_ACQUIRE_EXTRACT.into(),
        Binding::new(BindingMode::OrderedMany, &[lain_bridge::anything::ID]),
    );
    bindings.insert(
        lain_bridge::tagger::CAP_MEDIA_TAG.into(),
        Binding::new(BindingMode::OrderedMany, &[lain_bridge::tagger::ID]),
    );
    Composition { version: COMPOSITION_VERSION, bindings }
}

/// Server construction options.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub version: String,
    /// SSE keep-alive and token re-check interval.
    pub keep_alive: Duration,
    /// How long a private-library unlock outlives the session's last
    /// event stream (D-294).
    pub unlock_grace: Duration,
    /// Debounce for the `modules.json` watch.
    pub reload_debounce: Duration,
    /// Metadata backfill after every scan (`LAIN_AUTO_ENRICH=0` turns it
    /// off).
    pub auto_enrich: bool,
    /// Library file watching (`--watch=0` / `LAIN_WATCH=0` turns it off).
    pub watch: bool,
    /// Quiet window before a changed library is rescanned.
    pub watch_debounce: Duration,
    /// The Omarchy `colors.toml` the theme reads; `None` resolves
    /// `LAIN_OMARCHY_COLORS`, then the host's default location.
    pub theme_path: Option<PathBuf>,
    /// Where the network metadata providers live (`LAIN_METADATA_*_URL`
    /// in `lain serve`).
    pub metadata_endpoints: lain_metadata::Endpoints,
    /// No outbound HTTP at all: remote providers fail at once (tests).
    pub offline: bool,
    /// The AniList connector's API roots (`LAIN_LISTLINK_ANILIST_*_URL`
    /// in `lain serve`).
    pub anilist_endpoints: lain_lists::anilist::Endpoints,
    /// The scheduled list import (`--list-sync=0` / `LAIN_LIST_SYNC=0`
    /// leaves manual syncs only).
    pub list_sync: bool,
    pub list_sync_interval: Duration,
    /// The torrent engine's inbound port; `None` reads
    /// `LAIN_ACQUIRE_LISTEN_PORT`, then the saved settings (51413).
    pub acquire_listen_port: Option<u16>,
    /// The acquisition monitor period.
    pub acquire_tick: Duration,
    /// The web SPA the binary embeds (D-235); none in tests by default.
    pub web: crate::webui::WebAssets,
}

impl Config {
    pub fn new(data_dir: &Path, version: &str) -> Self {
        Config {
            data_dir: data_dir.to_path_buf(),
            version: version.into(),
            keep_alive: Duration::from_secs(15),
            unlock_grace: crate::privacy::LEASE_GRACE,
            reload_debounce: Duration::from_millis(200),
            auto_enrich: true,
            watch: true,
            watch_debounce: lain_ingest::DEFAULT_DEBOUNCE,
            theme_path: None,
            metadata_endpoints: lain_metadata::Endpoints::public(),
            offline: false,
            anilist_endpoints: lain_lists::anilist::Endpoints::default(),
            list_sync: true,
            list_sync_interval: lain_lists::links::SYNC_INTERVAL,
            acquire_listen_port: None,
            acquire_tick: Duration::from_secs(2),
            web: crate::webui::WebAssets::none(),
        }
    }
}

/// Writes a JSON document atomically (temp file + rename, 0600), like
/// Go's `store.Dir.Save`.
pub fn save_doc(path: &Path, v: &impl serde::Serialize) -> Result<(), String> {
    let mut raw = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    raw.push(b'\n');
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, &raw).map_err(|e| format!("{}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

pub struct App {
    pub data_dir: PathBuf,
    /// The embedded web SPA.
    pub web: crate::webui::WebAssets,
    pub version: String,
    pub keep_alive: Duration,
    reload_debounce: Duration,
    pub theme_path: Option<PathBuf>,
    pub store: Arc<Store>,
    /// The outbound HTTP client every network provider shares (D-200).
    pub http: lain_http::Client,
    /// Linked list accounts, imports and scrobbles (lists module).
    pub links: Arc<lain_lists::Links>,
    social: Arc<lain_social::Social>,
    list_sync: Option<Duration>,
    secret: Vec<u8>,
    pub registry: Arc<Registry>,
    pub libraries: Libraries,
    pub roots: Arc<RwLock<Roots>>,
    pub unlocks: Unlocks,
    pub modules: RwLock<ModuleSet>,
    pub events: EventBus,
    /// Library scans (`/api/library/scan`) and the watch loop.
    pub scanner: Arc<Scanner>,
    /// Visual media tagging controller (`/api/library/tag`).
    pub tagger: crate::tagger::TagController,
    watch: bool,
    watch_provider: Arc<SourceWatch>,
    pub avatars: Avatars,
    /// The watch module: transcoder, thumbnails, local playback and the
    /// transcode settings (D-190).
    pub media: lain_watch::Watch,
    /// The acquire module's view of `http` (indexers, `.torrent` links,
    /// subtitle files).
    pub acquire_http: Arc<dyn lain_downloads::Http>,
    /// The server download manager (`/api/downloads`).
    pub downloads: Arc<lain_downloads::Manager>,
    /// The acquire module; unset when its engine could not start (the
    /// routes answer 503).
    pub acquire: std::sync::OnceLock<Arc<lain_acquire::Manager>>,
    provisioner: Mutex<Option<Provisioner>>,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    pub(crate) stopping: Arc<AtomicBool>,
    background_started: AtomicBool,
    pub(crate) thumb_maintaining: AtomicBool,
}

impl App {
    /// Opens the data dir and builds the server state.
    pub fn open(cfg: Config) -> Result<Arc<App>, String> {
        let dir = &cfg.data_dir;
        let store = Arc::new(Store::open(dir).map_err(|e| e.to_string())?);
        let secret = lain_auth::load_or_create_secret(&store).map_err(|e| e.to_string())?;

        let comp_path = dir.join("composition.json");
        let mut comp = default_composition();
        if comp_path.exists() {
            let raw = std::fs::read(&comp_path).map_err(|e| format!("{}: {e}", comp_path.display()))?;
            let mut saved: Composition =
                serde_json::from_slice(&raw).map_err(|e| format!("corrupt document composition.json: {e}"))?;
            if !saved.bindings.is_empty() {
                let from = saved.version;
                let added = saved.upgrade(&default_composition());
                adopt_new_providers(&mut saved, from);
                if !added.is_empty() {
                    tracing::info!(added = %added.join(","), "new capabilities from defaults");
                }
                comp = saved;
            }
        }
        let roots = Arc::new(RwLock::new(Roots::load(dir)?));
        let registry = Arc::new(Registry::new(comp.clone()));
        registry.register(Arc::new(Catalog::with_roots(store.clone(), roots.clone())));
        registry.register(Arc::new(Userstate::new(store.clone())));
        registry.register(Arc::new(crate::integration::ImportIdentifier::new(store.clone(), roots.clone())));
        registry.register(Arc::new(lain_ingest::Sidecar));
        for id in lain_identify::Identifier::ALL {
            registry.register(Arc::new(id));
        }
        registry.register(Arc::new(lain_identify::Tokenizer));
        registry.register(Arc::new(lain_ingest::Filesystem));
        let watch_provider = Arc::new(SourceWatch::new(cfg.watch_debounce, true));
        registry.register(watch_provider.clone());
        let libs_store = (store.clone(), roots.clone());
        let library_source: lain_ingest::scanner::LibrarySource =
            Arc::new(move || Libraries::new(libs_store.0.clone(), libs_store.1.clone()).list().unwrap_or_default());
        let scanner = Scanner::new(&registry, library_source, cfg.auto_enrich);
        let weak_scanner = Arc::downgrade(&scanner);
        let enrich_scanner = weak_scanner.clone();
        let progress: lain_ingest::scan::Progress = Arc::new(move |step: lain_ingest::Step<'_>| {
            if let Some(s) = weak_scanner.upgrade() {
                s.step(step);
            }
        });
        registry.register(Arc::new(lain_ingest::Runner::new(&registry, Some(progress))));
        registry.register(Arc::new(lain_metadata::Nfo));
        let http = lain_http::Client::new(lain_http::Config {
            user_agent: format!("lain/{}", cfg.version),
            offline: cfg.offline,
            ..lain_http::Config::default()
        })
        .map_err(|e| e.to_string())?;
        // The metadata providers get a client that gives up on a dead
        // host quickly: a scan asks them title after title and waits for
        // each answer, and a provider that does not answer is left out
        // after two failures, which the default connect timeout made a
        // minute.
        let metadata_http = lain_http::Client::new(lain_http::Config {
            user_agent: format!("lain/{}", cfg.version),
            offline: cfg.offline,
            connect_timeout: Duration::from_secs(3),
            ..lain_http::Config::default()
        })
        .map_err(|e| e.to_string())?;
        for p in lain_metadata::Remote::new(metadata_http, cfg.metadata_endpoints.clone()).providers() {
            registry.register(p);
        }
        registry.register(Arc::new(lain_subtitle::OpenSubtitles::new(http.clone())));
        lain_lists::register(&registry, store.clone(), cfg.anilist_endpoints.clone(), http.clone());
        let links = Arc::new(lain_lists::Links::open(&store, registry.clone())?);
        let social = Arc::new(lain_social::Social::new(store.clone()));
        registry.register(social.clone());
        registry.register(Arc::new(lain_metadata::Enricher::new(&registry, store.clone()).with_progress(Arc::new(
            move |done, total| {
                if let Some(s) = enrich_scanner.upgrade() {
                    s.enrich_progress(done, total);
                }
            },
        ))));
        registry.register(Arc::new(theme_mod::Theme));
        registry.register(Arc::new(backup_mod::Bundle));
        registry.register(Arc::new(ComicArchive::new()));
        registry.register(Arc::new(lain_read::book::BookProvider { books: crate::books::books() }));
        registry.register(Arc::new(lain_read::book::BookMetadata { books: crate::books::books() }));
        // First boot adopts integration credentials from the environment;
        // an operator's save is never overwritten.
        if let Some(seed) = lain_admin::integrations::from_env() {
            lain_admin::integrations::ensure(&store, &seed).map_err(|e| e.to_string())?;
        }
        let media = lain_watch::Watch::open(dir, store.clone());
        media.register(&registry);
        // Acquire: bounded fetches through the shared client; downloads
        // stream plain http in-tree and https through it (D-209).
        let acquire_http: Arc<dyn lain_downloads::Http> =
            Arc::new(lain_acquire::net::LainHttp { client: http.clone(), max_body: 16 << 20 });
        registry.register(Arc::new(lain_acquire::Torznab::new(acquire_http.clone())));
        let fetch = Arc::new(lain_acquire::net::Routed {
            plain: lain_downloads::PlainHttp::new(),
            tls: lain_acquire::net::LainHttp { client: http.clone(), max_body: lain_acquire::net::HTTPS_DOWNLOAD_CAP },
            offline: cfg.offline,
        });
        let downloads = lain_downloads::Manager::open(store.clone(), lain_downloads::default_settings(dir), fetch)
            .map_err(|e| format!("downloads: {e}"))?;

        let mut known: BTreeSet<String> = registry.providers().into_iter().collect();
        known.extend(COMPONENT_SERVED.iter().map(|s| s.to_string()));
        known.extend(manifest_ids(&dir.join("plugins")));
        comp.validate(&known).map_err(|e| format!("composition: {e}"))?;
        save_doc(&comp_path, &registry.composition())?;

        let app = Arc::new(App {
            data_dir: dir.clone(),
            web: cfg.web,
            version: cfg.version,
            keep_alive: cfg.keep_alive,
            reload_debounce: cfg.reload_debounce,
            theme_path: cfg.theme_path,
            avatars: Avatars::new(dir),
            libraries: Libraries::new(store.clone(), roots.clone()),
            roots,
            unlocks: Unlocks::with_grace(cfg.unlock_grace),
            store,
            http,
            links,
            social,
            list_sync: cfg.list_sync.then_some(cfg.list_sync_interval),
            secret,
            registry,
            modules: RwLock::new(ModuleSet::new(modules::builtin())),
            events: EventBus::new(),
            scanner,
            tagger: crate::tagger::TagController::new(),
            watch: cfg.watch,
            watch_provider,
            media,
            acquire_http,
            downloads,
            acquire: std::sync::OnceLock::new(),
            provisioner: Mutex::new(None),
            watcher: Mutex::new(None),
            stopping: Arc::new(AtomicBool::new(false)),
            background_started: AtomicBool::new(false),
            thumb_maintaining: AtomicBool::new(false),
        });
        app.tagger.bind(&app);
        // A corrupt modules.json fails the boot (never silently
        // ignored); later edits that do not parse keep the last state.
        let doc = app.read_modules_doc()?;
        app.apply_modules(doc.as_ref());
        let weak = Arc::downgrade(&app);
        app.scanner.set_sink(Arc::new(move |ev| {
            if let Some(app) = weak.upgrade() {
                app.publish_scan(ev);
            }
        }));
        app.hook_watch_events();
        app.hook_social_events();
        app.hook_downloads();
        let port = cfg
            .acquire_listen_port
            .or_else(|| std::env::var("LAIN_ACQUIRE_LISTEN_PORT").ok().and_then(|p| p.trim().parse().ok()));
        app.start_acquire(port, cfg.acquire_tick);
        Ok(app)
    }

    pub fn auth(&self) -> Auth<'_> {
        Auth::new(&self.store, self.secret.clone())
    }

    /// Verifies a token against live state.
    pub fn verify(&self, token: &str) -> Option<Verified> {
        self.auth().verify(token).ok()
    }

    // ---- private libraries (D-156) ----------------------------------

    /// Current account visibility policy for this verified identity.
    pub fn access(&self, v: &Verified) -> privacy::Access {
        self.access_for(&v.user_id, v.is_admin())
    }

    /// Current account visibility policy for a subscriber or account id.
    pub fn access_for(&self, user_id: &str, admin: bool) -> privacy::Access {
        if admin {
            return privacy::Access::unrestricted(user_id, true);
        }
        match self.auth().get_public(user_id) {
            Some(u) => privacy::Access::from_user(&u),
            None => privacy::Access {
                user_id: user_id.to_string(),
                admin: false,
                lists_private: false,
                libraries: Some(Vec::new()),
                max_audience: lain_api::AUDIENCE_EVERYONE.to_string(),
            },
        }
    }

    /// Whether the library record is listed for this session.
    pub fn record_visible(&self, lib: &Library, v: &Verified) -> bool {
        let access = self.access(v);
        privacy::record_visible(lib, &access)
    }

    /// Libraries whose items this session may not see.
    pub fn hidden_libraries(&self, v: &Verified) -> Vec<String> {
        let access = self.access(v);
        self.libraries
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter(|l| !privacy::items_visible(l, &self.unlocks, &access, &v.session))
            .map(|l| l.id)
            .collect()
    }

    /// A catalog item, if it exists and this session may see it.
    pub fn visible_item(&self, v: &Verified, item_id: &str) -> Option<CatalogItem> {
        let (out, _) = self.registry.call_one(CAP_CATALOG_READ, "get", json!({"id": item_id})).ok()?;
        let it: CatalogItem = serde_json::from_value(out).ok()?;
        let access = self.access(v);
        match self.libraries.get(&it.library_id) {
            Some(lib) if !privacy::items_visible(&lib, &self.unlocks, &access, &v.session) => None,
            _ => Some(it),
        }
    }

    /// Whether the catalog knows an item (any library).
    pub fn item_exists(&self, item_id: &str) -> bool {
        self.registry.call_one(CAP_CATALOG_READ, "get", json!({"id": item_id})).is_ok()
    }

    /// The library an item belongs to, if any (event & visibility filters).
    pub(crate) fn library_of(&self, item_id: &str) -> Option<Library> {
        let (out, _) = self.registry.call_one(CAP_CATALOG_READ, "get", json!({"id": item_id})).ok()?;
        let lib_id = out["library_id"].as_str()?.to_string();
        self.libraries.get(&lib_id)
    }

    /// `library-changed`, delivered only to who may see the record.
    pub fn publish_library(&self, lib: &Library, data: Value) {
        let lib = lib.clone();
        self.events.publish_where("library-changed", data, &|s: &SubInfo| {
            let access = self.access_for(&s.user_id, s.admin);
            privacy::record_visible(&lib, &access)
        });
    }

    /// `progress-changed` for the user's own streams, delivered only to
    /// sessions allowed to see the item's library.
    pub fn publish_progress(&self, user_id: &str, item_id: &str, data: Value) {
        let lib = self.library_of(item_id);
        self.events.publish_where("progress-changed", data, &|s: &SubInfo| {
            s.user_id == user_id
                && lib.as_ref().is_none_or(|l| {
                    let access = self.access_for(&s.user_id, s.admin);
                    privacy::items_visible(l, &self.unlocks, &access, &s.session)
                })
        });
    }

    /// Scan progress as `/api/events`: `scan-state` for everyone (the
    /// unreadable roots of private libraries only to admins), and
    /// `library-changed` `scanned` to who may see the library.
    fn publish_scan(self: &Arc<Self>, ev: ScanEvent) {
        if let ScanEvent::Enrich(st) = ev {
            let done = st.state == "done";
            // Counts only, nothing about a library: everyone may hear it.
            self.events.publish(crate::events::Scope::All, "enrich-state", json!(st));
            if done && self.background_started.load(Ordering::Relaxed) {
                self.schedule_maintain_thumbnails();
                self.schedule_tag_if_ready();
            }
            return;
        }
        let (state, trigger, libraries, libraries_done, status) = match ev {
            ScanEvent::Started { trigger, libraries } => ("running".to_string(), trigger, libraries, 0, None),
            ScanEvent::Library { done, libraries, libraries_done, trigger } => {
                if let Some(lib) = self.libraries.get(&done.library_id) {
                    let c = &done.commit;
                    self.publish_library(
                        &lib,
                        json!({"library_id": lib.id, "action": "scanned", "items": done.identified,
                               "missing": c.missing, "restored": c.restored, "migrated": c.migrated}),
                    );
                }
                ("running".to_string(), trigger, libraries, libraries_done, None)
            }
            ScanEvent::Finished(st) => (st.state.clone(), st.trigger.clone(), 0, 0, Some(*st)),
            ScanEvent::Enrich(_) => return,
        };
        let mut data =
            json!({"state": state, "trigger": trigger, "libraries": libraries, "libraries_done": libraries_done});
        if let Some(st) = &status {
            let n = st.stats.as_ref().map(|s| s.libraries).unwrap_or(0);
            data["libraries"] = json!(n);
            data["libraries_done"] = json!(n);
            if !st.error.is_empty() {
                data["error"] = json!(st.error);
            }
        }
        let full = status.as_ref().and_then(|s| s.stats.clone());
        // Every subscriber gets the same progress, and the unreadable
        // roots it may be told about: the folder and name of a private
        // library that is locked in this session, or that its account
        // cannot see, are never sent, admins included (D-293).
        let base = data;
        let libs = self.libraries.list().unwrap_or_default();
        self.events.publish_each("scan-state", &|s: &SubInfo| {
            let mut data = base.clone();
            if let Some(stats) = &full {
                let access = self.access_for(&s.user_id, s.admin);
                data["stats"] = json!(self.scrub_stats(&libs, stats.clone(), &access, &s.session));
            }
            Some(data)
        });
    }

    /// Scan stats as this session may read them (see [`Self::scrub_stats`]).
    pub fn visible_stats(&self, v: &Verified, stats: lain_api::ScanStats) -> lain_api::ScanStats {
        let libs = self.libraries.list().unwrap_or_default();
        self.scrub_stats(&libs, stats, &self.access(v), &v.session)
    }

    /// Unreadable roots name a library and its folder. A library whose
    /// items this session may see keeps its entry; a private one that is
    /// locked here keeps a blank one (something is wrong, and that is all
    /// it says); one the account cannot see at all is dropped.
    fn scrub_stats(
        &self,
        libs: &[Library],
        mut stats: lain_api::ScanStats,
        access: &privacy::Access,
        session: &str,
    ) -> lain_api::ScanStats {
        stats.unreadable = stats
            .unreadable
            .into_iter()
            .filter_map(|mut u| {
                let Some(lib) = libs.iter().find(|l| l.id == u.library_id) else { return Some(u) };
                if privacy::items_visible(lib, &self.unlocks, access, session) {
                    Some(u)
                } else if privacy::record_visible(lib, access) {
                    u.name.clear();
                    u.path.clear();
                    u.reason = "unreadable".into();
                    Some(u)
                } else {
                    None
                }
            })
            .collect();
        stats
    }

    /// Re-reads `roots.json`; a bad edit is logged and ignored.
    pub fn reload_roots(&self) {
        match Roots::load(&self.data_dir) {
            Ok(r) => {
                *self.roots.write().unwrap_or_else(|e| e.into_inner()) = r;
                tracing::info!("roots.json applied");
            }
            Err(e) => tracing::error!(err = %e, "roots.json not applied; keeping the current roots"),
        }
    }

    pub fn modules_path(&self) -> PathBuf {
        self.data_dir.join("modules.json")
    }

    fn read_modules_doc(&self) -> Result<Option<modules::ModulesDoc>, String> {
        match std::fs::read(self.modules_path()) {
            Ok(raw) => modules::parse_doc(&raw).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("modules.json: {e}")),
        }
    }

    /// Applies a modules document: unbinds disabled modules'
    /// capabilities, rebinds enabled ones and announces each change.
    pub fn apply_modules(&self, doc: Option<&modules::ModulesDoc>) {
        let mut set = self.modules.write().unwrap_or_else(|e| e.into_inner());
        let caps_before: BTreeMap<String, Vec<String>> =
            set.defs().iter().map(|d| (d.id.clone(), d.capabilities.clone())).collect();
        let (changes, warnings) = set.apply(doc);
        for w in warnings {
            tracing::warn!(warning = %w, "modules.json");
        }
        for c in &changes {
            match (c.enabled, set.get(&c.id).is_some()) {
                (true, _) => {
                    let caps = set.get(&c.id).map(|d| d.capabilities.clone()).unwrap_or_default();
                    self.registry.resume(&c.id, &caps);
                }
                (false, true) => {
                    let caps = set.exclusive_capabilities(&c.id);
                    self.registry.suspend(&c.id, &caps);
                }
                (false, false) => {
                    // A declared module vanished: release what it held.
                    let caps = caps_before.get(&c.id).cloned().unwrap_or_default();
                    self.registry.resume(&c.id, &caps);
                }
            }
            tracing::info!(module = %c.id, enabled = c.enabled, "module state");
        }
        drop(set);
        for c in changes {
            let state = self.module_state(&c.id);
            self.events.publish(
                Scope::All,
                "module-state",
                json!({"module": c.id, "enabled": c.enabled, "state": state}),
            );
        }
    }

    /// Re-reads `modules.json`; a bad edit is logged and ignored.
    pub fn reload_modules(&self) {
        match self.read_modules_doc() {
            Ok(doc) => self.apply_modules(doc.as_ref()),
            Err(e) => tracing::error!(err = %e, "modules.json not applied; keeping the current module state"),
        }
    }

    fn capability_view(&self, comp: &Composition, cap: &str, probe: bool) -> (Value, bool, bool) {
        let bound = comp.bindings.get(cap);
        let healthy = probe && bound.is_some() && self.registry.capability_healthy(cap);
        let providers = bound.map(|b| b.providers.clone()).unwrap_or_default();
        (
            json!({"capability": cap, "bound": bound.is_some(), "healthy": healthy, "providers": providers}),
            bound.is_some(),
            healthy,
        )
    }

    /// `disabled`, `unavailable` (nothing of it is served by this
    /// server), `degraded` (a served capability has no healthy
    /// provider) or `active`.
    pub fn module_state(&self, id: &str) -> String {
        self.module_view(id).and_then(|v| v["state"].as_str().map(str::to_string)).unwrap_or_else(|| "disabled".into())
    }

    pub fn module_view(&self, id: &str) -> Option<Value> {
        let set = self.modules.read().unwrap_or_else(|e| e.into_inner());
        let d = set.get(id)?.clone();
        let enabled = set.is_enabled(id);
        drop(set);
        let comp = self.registry.composition();
        let mut caps = Vec::new();
        let (mut any_bound, mut all_healthy) = (false, true);
        for c in &d.capabilities {
            let (v, bound, healthy) = self.capability_view(&comp, c, enabled);
            any_bound |= bound;
            if bound && !healthy {
                all_healthy = false;
            }
            caps.push(v);
        }
        let state = if !enabled {
            "disabled"
        } else if !any_bound && !d.required {
            "unavailable"
        } else if !all_healthy {
            "degraded"
        } else {
            "active"
        };
        Some(json!({
            "id": d.id,
            "name": d.name,
            "required": d.required,
            "enabled": enabled,
            "state": state,
            "capabilities": caps,
            "routes": d.routes,
            "library_kinds": d.library_kinds,
            "ui": d.ui,
            "components": d.components,
        }))
    }

    /// The `GET /api/modules` document.
    pub fn modules_view(&self) -> Value {
        let ids: Vec<String> =
            self.modules.read().unwrap_or_else(|e| e.into_inner()).defs().iter().map(|d| d.id.clone()).collect();
        let list: Vec<Value> = ids.iter().filter_map(|id| self.module_view(id)).collect();
        json!({"format": modules::FORMAT, "modules": list})
    }

    /// The disabled module owning a route, if any.
    pub fn disabled_owner(&self, path: &str) -> Option<String> {
        let set = self.modules.read().unwrap_or_else(|e| e.into_inner());
        let owner = set.route_owner(path)?;
        (!set.is_enabled(&owner.id)).then(|| owner.id.clone())
    }

    /// Whether some module owns a route (enabled or not).
    pub fn save_composition(&self) -> Result<(), String> {
        save_doc(&self.data_dir.join("composition.json"), &self.registry.composition())
    }

    /// Starts a single-flight background thumbnail purge and local backfill pass.
    pub(crate) fn schedule_maintain_thumbnails(self: &Arc<Self>) {
        if self.stopping.load(Ordering::Relaxed)
            || self.thumb_maintaining.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err()
        {
            return;
        }
        let weak_thumbs = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("thumbnail-maintain".into())
            .spawn(move || crate::watch::maintain_thumbnails(weak_thumbs))
            .is_err()
        {
            self.thumb_maintaining.store(false, Ordering::Release);
        }
    }

    /// Starts an incremental visual tagging pass when the tagger component is
    /// healthy, at least one library has visual tagging configured, and the
    /// operator has not manually stopped visual tagging.
    pub(crate) fn schedule_tag_if_ready(&self) {
        if self.stopping.load(Ordering::Relaxed)
            || !self.background_started.load(Ordering::Relaxed)
            || self.tagger.paused()
        {
            return;
        }
        let any_enabled = self.libraries.list().unwrap_or_default().iter().any(|l| l.tagger_model().is_some());
        if any_enabled && self.registry.capability_healthy(lain_bridge::tagger::CAP_MEDIA_TAG) {
            self.tagger.request(lain_api::TagRequest::default());
        }
    }

    /// Starts the component provisioner and the `modules.json` watch.
    pub fn start_background(self: &Arc<Self>) {
        self.background_started.store(true, Ordering::Relaxed);
        let prov = Provisioner::new(&self.data_dir.join("plugins"), self.registry.clone());
        let weak: Weak<App> = Arc::downgrade(self);
        prov.on_change(move |c| {
            if let Some(app) = weak.upgrade() {
                let (provider, action) = match c {
                    PluginChange::Installed(id) => (id.clone(), "installed"),
                    PluginChange::Removed(id) => (id.clone(), "removed"),
                };
                app.events.publish(Scope::Admins, "plugin-changed", json!({"provider": provider, "action": action}));
            }
        });
        if let Err(e) = prov.start() {
            // Never a failed boot: the operator learns why live installs
            // do not land.
            tracing::warn!(err = %e, "component provisioning disabled");
        }
        *self.provisioner.lock().unwrap_or_else(|e| e.into_inner()) = Some(prov);
        self.watch_modules();
        if let Some(every) = self.list_sync {
            self.links.start(every);
        }
        if self.watch {
            self.scanner.start_watching();
        }
        self.downloads.start();
        if let Some(m) = self.acquire.get() {
            m.start();
        }
        self.schedule_maintain_thumbnails();

        // ffmpeg is probed for a hardware backend off the boot path
        // (D-192): the first boot saves the policy with the best one, and a
        // later boot moves a policy nobody tuned to today's best (a GPU that
        // was added, or one a fixed probe now finds).
        // The probe holds only the transcoder, never the App (and its
        // store), so a server that stops meanwhile closes at once.
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("transcode-hardware".into())
            .spawn(move || {
                let Some((transcoder, saved)) =
                    weak.upgrade().map(|a| (a.media.transcoder.clone(), a.media.settings.get()))
                else {
                    return;
                };
                // Requests probe with the saved ffmpeg and device: warm
                // that set as well, so no request waits for a probe the
                // boot could run (one probe with the shipped settings
                // below, unless the operator moved ffmpeg or the device).
                transcoder.warm(&saved);
                let base = lain_watch::settings::defaults();
                let hw = transcoder.probe(&base).hardware;
                let Some(app) = weak.upgrade() else { return };
                if app.media.settings.has().unwrap_or(true) {
                    let saved = app.media.settings.get();
                    if let Some(next) = lain_watch::settings::repick_hardware(&saved, &hw) {
                        match app.media.settings.put(&next) {
                            Ok(_) => tracing::info!(
                                from = %saved.hardware_acceleration,
                                hardware = %next.hardware_acceleration,
                                "transcode hardware re-picked"
                            ),
                            Err(e) => tracing::warn!(err = %e, "transcode hardware not re-picked"),
                        }
                    }
                    return;
                }
                let chosen = lain_watch::settings::with_automatic_hardware(&base, &hw);
                match app.media.settings.ensure(&chosen) {
                    Ok(false) => {
                        tracing::info!(hardware = %chosen.hardware_acceleration, "transcode settings initialized")
                    }
                    Ok(true) => {}
                    Err(e) => tracing::warn!(err = %e, "transcode settings not initialized"),
                }
            })
            .ok();
    }

    /// `transcode-changed` to the session's owner and admins, and
    /// `progress-changed` for positions local playback measured; items
    /// of a private library reach only sessions that unlocked it.
    fn hook_watch_events(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.media.transcoder.on_change(move |s| {
            let Some(app) = weak.upgrade() else { return };
            let lib = if s.item_id.is_empty() { None } else { app.library_of(&s.item_id) };
            let data = json!({"session": s.session, "state": s.state, "item_id": s.item_id});
            let owner = s.user_id.clone();
            app.events.publish_where("transcode-changed", data, &|sub: &SubInfo| {
                (sub.admin || (!owner.is_empty() && sub.user_id == owner))
                    && lib.as_ref().is_none_or(|l| {
                        let access = app.access_for(&sub.user_id, sub.admin);
                        privacy::items_visible(l, &app.unlocks, &access, &sub.session)
                    })
            });
        });
        let weak = Arc::downgrade(self);
        self.media.local.on_progress(move |user, item, out| {
            if let Some(app) = weak.upgrade() {
                app.publish_progress(user, item, json!({"item_id": item, "progress": out}));
            }
        });
    }

    /// `list-changed` to the account's streams; `social-notification`
    /// to the recipient's (see `social::publish_notification`).
    fn hook_social_events(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.links.on_change(Arc::new(move |user: &str, data: Value| {
            if let Some(app) = weak.upgrade() {
                app.events.publish(Scope::User(user.to_string()), "list-changed", data);
            }
        }));
        let weak = Arc::downgrade(self);
        self.social.on_notify(Arc::new(move |n: &lain_api::Notification| {
            if let Some(app) = weak.upgrade() {
                crate::social::publish_notification(&app, n);
            }
        }));
    }

    fn watch_modules(self: &Arc<Self>) {
        // One watch on the data dir for both documents; a pass reloads
        // whichever changed.
        let (tx, rx) = std::sync::mpsc::channel::<&'static str>();
        let w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                for p in &ev.paths {
                    match p.file_name().and_then(|n| n.to_str()) {
                        Some("modules.json") => {
                            let _ = tx.send("modules");
                        }
                        Some(roots::FILE_NAME) => {
                            let _ = tx.send("roots");
                        }
                        _ => {}
                    }
                }
            }
        });
        let mut w = match w {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(err = %e, "modules.json watch unavailable");
                return;
            }
        };
        if let Err(e) = w.watch(&self.data_dir, RecursiveMode::NonRecursive) {
            tracing::warn!(err = %e, "modules.json watch unavailable");
            return;
        }
        *self.watcher.lock().unwrap_or_else(|e| e.into_inner()) = Some(w);
        let weak = Arc::downgrade(self);
        let stopping = self.stopping.clone();
        let debounce = self.reload_debounce;
        std::thread::Builder::new()
            .name("modules-watch".into())
            .spawn(move || {
                loop {
                    match rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(first) => {
                            let mut which = BTreeSet::from([first]);
                            while let Ok(more) = rx.recv_timeout(debounce) {
                                which.insert(more);
                            }
                            match weak.upgrade() {
                                Some(app) if !stopping.load(Ordering::SeqCst) => {
                                    if which.contains("roots") {
                                        app.reload_roots();
                                    }
                                    if which.contains("modules") {
                                        app.reload_modules();
                                    }
                                }
                                _ => return,
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if stopping.load(Ordering::SeqCst) || weak.strong_count() == 0 {
                                return;
                            }
                        }
                        Err(_) => return,
                    }
                }
            })
            .ok();
    }

    /// Ends streams, stops watches and components.
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.scanner.stop();
        self.links.stop();
        self.watch_provider.close();
        self.events.close_all();
        self.media.close();
        self.downloads.close();
        if let Some(m) = self.acquire.get() {
            m.close();
        }
        self.watcher.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(p) = self.provisioner.lock().unwrap_or_else(|e| e.into_inner()).take() {
            p.close();
        }
    }
}

/// Provider ids declared by manifests in a plugins dir.
fn manifest_ids(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|raw| serde_json::from_slice::<lain_component::Manifest>(&raw).ok())
        .map(|m| m.id)
        .filter(|id| !id.is_empty())
        .collect()
}
