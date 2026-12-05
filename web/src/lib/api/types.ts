/*
 * Wire types mirrored from the Go server. Every interface names its
 * source contract so a backend change is easy to trace:
 *   internal/contracts/media.go, internal/auth/auth.go,
 *   internal/gateway/server.go.
 *
 * These are the exact JSON shapes the gateway encodes; do not add
 * fields the server does not send.
 */

/** internal/contracts.CatalogItem (media.go). */
/** What `DELETE /api/items/{id}` did (D-301), on the item it answers. */
export interface ItemRemoval {
	/** The file was there and is gone; false when it was already gone. */
	file: boolean;
	/** Bytes released: the file and its sidecars (nothing for a file another hard link holds). */
	freed_bytes: number;
	sidecars: number;
	folders: number;
	/** Torrent copies removed, their seeding stopped. */
	downloads: number;
	/** A monitored title will not fetch it again. */
	not_wanted: boolean;
	still_linked: boolean;
}

export interface CatalogItem {
	id: string;
	library_id: string;
	kind: string;
	title: string;
	season: number;
	episode: number;
	year: number;
	file_path: string;
	size: number;
	confidence: number;
	origin: string;
	provenance: string;
	updated_at: number;
	/** The file vanished from the library root (D-068): the row is kept
	 * and the flag clears on its own when the path comes back. */
	missing?: boolean;
	/** What the item's thumbnail is (D-282); absent from an older server. */
	thumbnail?: ThumbnailInfo;
	/**
	 * D-287: the file cannot be reached right now, told on every read and
	 * never stored: `library` when its library's folder is missing or empty
	 * (an unmounted disk), `file` when only the file is gone. Absent when it
	 * is there, and from an older server.
	 */
	offline?: 'library' | 'file' | (string & {});
	/** Only on the answer of a delete (D-301). */
	removal?: ItemRemoval;
}

/**
 * What `GET /api/items/{id}/thumbnail` serves without a time (D-269),
 * told before it loads (D-282): a still that came with the file, a comic
 * archive's cover page (upright), or a frame cut from the video.
 */
export interface ThumbnailInfo {
	/** `title` (D-287): the file cannot be reached; its title's art stands in. */
	source: 'sidecar' | 'cover' | 'frame' | 'title' | (string & {});
	/** Width over height, when the server read the picture's header. */
	aspect?: number;
}

/** internal/contracts.CatalogPage (media.go). */
export interface CatalogPage {
	items: CatalogItem[];
	total: number;
	limit: number;
	offset: number;
	/**
	 * `title` when the page counts titles (D-283): `total`, `limit` and
	 * `offset` are titles and `items` holds every file of each. Absent on
	 * a page of files (an older server).
	 */
	group?: 'title' | (string & {});
}

/** internal/contracts.Library (media.go). */
/** Audience level for libraries and account ceilings (D-295). */
export type Audience = 'everyone' | 'teen' | 'mature';
export type TaggerProfile = 'off' | 'joytag' | 'haruka';

export interface Library {
	id: string;
	name: string;
	type: string;
	path: string;
	source: string;
	created_at: number;
	/** lain-rs (D-156): hidden until unlocked in this session. */
	private?: boolean;
	owner?: string;
	members?: string[];
	/** Present on private libraries: whether this session has not unlocked it. */
	locked?: boolean;
	/** Audience level (`everyone` when omitted). */
	audience?: Audience;
	/** lain-rs (D-157): the named root and the path inside it. */
	root?: string;
	root_path?: string;
	/** The admin's order, 1 first; absent for a library never ordered. */
	position?: number;
	/** D-302: metadata from the files next to the items only ("Fetch metadata online" off). */
	local_metadata?: boolean;
	/** Visual tagger profile (`joytag`; absent when off). */
	tagger?: TaggerProfile | (string & {});
}

/** GET /api/roots (lain-rs): this machine's root mapping. */
export interface LibraryRoot {
	name: string;
	path: string;
	aliases: string[];
	available: boolean;
}

/** GET /api/browse: server-side folder picker payload. */
export interface BrowseDir {
	name: string;
	path: string;
}

export interface BrowseResult {
	path: string;
	parent: string;
	detected: boolean;
	dirs: BrowseDir[];
}

/** internal/contracts.Progress (media.go). */
export interface Progress {
	item_id: string;
	user_id: string;
	position_sec: number;
	duration_sec: number;
	completed: boolean;
	updated_at: number;
}

/** internal/contracts.Plan (media.go). */
export interface PlaybackPlan {
	mode: 'direct' | 'transcode' | 'transcode-required' | string;
	asset: string;
	profile?: string;
	session?: string;
	state?: TranscodeState;
	streams?: MediaStream[];
	available: boolean;
	reason?: string;
	/** Why a transcode/remux is needed (D-042). */
	reasons?: string[];
	/** The probed media length in seconds (0/absent = the server did not
	 * probe). An HLS EVENT playlist only lists produced segments, so this
	 * is the only source of the real timeline while ffmpeg still runs. */
	duration_sec?: number;
}

export type TranscodeState = 'idle' | 'queued' | 'running' | 'ready' | 'failed';
export type TranscodeDelivery = 'hls' | 'progressive';
export type SubtitleMode = 'auto' | 'extract' | 'burn' | 'off';

export interface TranscodeSelection {
	delivery?: TranscodeDelivery;
	quality?: string;
	video_codec?: 'h264' | 'hevc' | 'av1' | string;
	audio_codec?: 'aac' | 'ac3' | 'eac3' | string;
	audio_stream?: number;
	subtitle_stream?: number;
	subtitle_mode?: SubtitleMode;
	/** Source position to begin the session at (resume/seek). */
	start_sec?: number;
	/** Client-side permissions, mirroring Jellyfin's PlaybackInfo flags. */
	allow_video_stream_copy?: boolean;
	allow_audio_stream_copy?: boolean;
	/** Codecs beyond H.264 this client decodes in fMP4; a source in one
	 * of them is copied instead of re-encoded (D-273). */
	video_copy_codecs?: string[];
	/** An effect the server renders into the session (D-274): one of
	 * `PlaybackOptions.effects`. */
	video_effect?: string;
	/** The viewer id of this start (D-281): attaches it to the session it
	 * starts or joins, so its release stops the session only when it was
	 * the last viewer. Never changes which session it is. */
	viewer?: string;
}

export interface TranscodeStatus {
	session: string;
	state: TranscodeState;
	profile: string;
	delivery?: TranscodeDelivery;
	method?: 'remux' | 'transcode' | string;
	cached?: boolean;
	/** HLS: the playlist is ready and the client can start playing. */
	playable?: boolean;
	/** Preparation fraction (0..1) while queued or running (D-039). */
	progress?: number;
	/** Live pipeline metrics while a job runs. */
	fps?: number;
	output_bitrate_kbps?: number;
	/** Per-stream direct flags: the stream is copied, not re-encoded. */
	video_direct?: boolean;
	audio_direct?: boolean;
	/** Owning account, present only in the admin session list. */
	user_id?: string;
	has_subtitle?: boolean;
	/** Where in the source the session's timeline begins, when not where it
	 * was asked to: a copied video stream starts at the keyframe at or before
	 * the asked start_sec. The clock and subtitle shifts count from it. */
	start_sec?: number;
	/** Pipeline facts (D-042): encoder actually used, hardware backend,
	 * software-fallback note and why the transcode is needed. */
	encoder?: string;
	hardware?: string;
	fallback?: string;
	reasons?: string[];
	video_codec?: string;
	audio_codec?: string;
	width?: number;
	height?: number;
	bitrate_kbps?: number;
	error_code?: string;
	error?: string;
	queued_at?: number;
	started_at?: number;
	finished_at?: number;
}

/** internal/contracts.TranscodeQuality (transcode.go). */
export interface TranscodeQuality {
	name: string;
	max_width?: number;
	max_height?: number;
	bitrate_kbps?: number;
}

/** GET /api/playback/options. */
export interface PlaybackOptions {
	default_delivery: TranscodeDelivery;
	deliveries: string[];
	qualities: TranscodeQuality[];
	/** Effects this server can render into a session; empty when none. */
	effects?: string[];
}

/** internal/contracts.TranscodeSettings (transcode.go). */
export interface TranscodeSettings {
	default_delivery: TranscodeDelivery;
	hls_segment_seconds: number;
	hls_segment_container: string;
	throttle: boolean;
	throttle_ahead_sec: number;
	segment_deletion: boolean;
	segment_keep_sec: number;
	idle_timeout_sec: number;
	cache_bytes: number;
	queue_size: number;
	max_concurrent: number;
	thread_count: number;
	max_muxing_queue_size: number;
	transcode_temp_path: string;
	remote_bitrate_limit_kbps: number;
	encoder_preset: string;
	crf: number;
	h264_preset: string;
	h265_preset: string;
	av1_preset: string;
	h264_crf: number;
	h265_crf: number;
	av1_crf: number;
	allow_hevc: boolean;
	allow_av1: boolean;
	qualities: TranscodeQuality[];
	audio_bitrate_kbps: number;
	audio_vbr: boolean;
	downmix_audio: boolean;
	downmix_audio_boost: number;
	downmix_stereo_algorithm: string;
	subtitle_mode: SubtitleMode;
	allow_subtitle_extraction?: boolean;
	fallback_font_path: string;
	fallback_font_enabled?: boolean;
	fallback_font_name: string;
	tone_mapping: boolean;
	tone_mapping_algorithm: string;
	tone_mapping_mode: string;
	tone_mapping_peak_nits: number;
	deinterlace: 'auto' | 'off' | string;
	deinterlace_method: string;
	deinterlace_double_rate: boolean;
	hardware_acceleration: string;
	hardware_decode_codecs: string[];
	hardware_encode: boolean;
	hardware_low_power: boolean;
	hardware_decode_10bit_hevc: boolean;
	hardware_decode_10bit_vp9: boolean;
	hardware_device: string;
	ffmpeg_path: string;
	ffprobe_path: string;
}

/** transcode.Transcoder.Probe (v3.go). */
export interface TranscodeCapabilities {
	/** The server can render video effects (libplacebo executes). */
	video_effects?: boolean;
	ffmpeg: string;
	encoders: string[];
	tone_mapping: boolean;
	tone_mapping_bt2390: boolean;
	hardware: Record<string, boolean>;
}

export interface TranscodeSettingsResponse {
	settings: TranscodeSettings;
	capabilities: TranscodeCapabilities;
}

export interface TranscodeSessionsResponse {
	sessions: TranscodeStatus[];
}

export interface MediaStream {
	index: number;
	type: 'video' | 'audio' | 'subtitle' | string;
	codec: string;
	profile?: string;
	pixel_format?: string;
	width?: number;
	height?: number;
	channels?: number;
	language?: string;
	title?: string;
	default?: boolean;
	forced?: boolean;
	color_transfer?: string;
	color_primaries?: string;
	convertible?: boolean;
}

/** internal/contracts.ScanStats (media.go). */
export interface ScanStats {
	libraries: number;
	candidates: number;
	identified: number;
	unidentified: number;
	errors: number;
	pruned: number;
	/** Files gone from a clean scan (marked, not deleted — D-068). */
	missing: number;
	/** Missing items whose file reappeared under the same path. */
	restored: number;
	migrated: number;
	/** Always 0 since D-302: see `ScanStatus.enrich`. */
	enriched: number;
	walk_errors: number;
	/** Roots behind walk_errors and any inaccessible root, in library order. */
	unreadable?: { library_id: string; name: string; path: string; reason: string }[];
	dirs: number;
	started_at: number;
	finished_at: number;
}

/** gateway.ScanStatus (server.go). */
export type ScanState = 'idle' | 'running' | 'done' | 'error';

/** Where a running scan is; `phase` is the furthest step reached. */
export interface ScanProgress {
	phase: 'walk' | 'identify' | 'commit';
	libraries: number;
	/** Roots whose listing finished; `files` grows with it. */
	libraries_walked: number;
	/** Roots committed to the catalog. */
	libraries_done: number;
	files: number;
	files_done: number;
}

/** D-302: the metadata pass, a job of its own beside the scan. */
export interface EnrichStatus {
	state: 'running' | 'done' | 'error';
	started_at?: number;
	finished_at?: number;
	/** Items without an overlay to ask about (grows to its value as the pass starts). */
	total: number;
	done: number;
	enriched: number;
	/** Left out: no provider knew them last time (retry asks again). */
	skipped?: number;
	error?: string;
}

/** Visual tagging pass (`GET /api/library/tag`). */
export interface TagStatus {
	state: 'idle' | 'running' | 'stopping' | 'stopped' | 'done' | 'error';
	available?: boolean;
	queued?: boolean;
	started_at?: number;
	finished_at?: number;
	total: number;
	done: number;
	tagged: number;
	skipped?: number;
	failed?: number;
	current_library?: string;
	current_model?: string;
	device?: string;
	error?: string;
}

export interface ScanStatus {
	state: ScanState;
	started_at?: number;
	finished_at?: number;
	stats?: ScanStats;
	/** Present while the scan runs. */
	progress?: ScanProgress;
	error?: string;
	/** What started this scan: a button press or the filesystem watcher. */
	trigger?: 'manual' | 'watch';
	/** D-286: a scan asked for while this one runs; it starts by itself after. */
	queued?: boolean;
	/** D-302: the metadata pass; absent until one has run. */
	enrich?: EnrichStatus;
}

/** internal/contracts.Enrichment (media.go). */
export interface Enrichment {
	item_id: string;
	provider: string;
	remote_id: string;
	title: string;
	year?: number;
	genres?: string[];
	synopsis?: string;
	poster?: string;
	cover?: string;
	fetched_at: number;
}

/** internal/auth.User (auth.go); PassHash is nulled by Public(). */
export interface User {
	id: string;
	/**
	 * D-071's one language, kept for older clients: since D-280 the
	 * subtitle language when one is set, else the audio language.
	 */
	preferred_language?: string;
	/** D-280: ISO 639-2; absent plays the file's default audio. */
	preferred_audio_language?: string;
	/** D-280: ISO 639-2; absent when none is preferred. */
	preferred_subtitle_language?: string;
	/** D-280: absent is `auto`. Read all three with `trackPreferences()`. */
	preferred_subtitle_mode?: 'auto' | 'always' | 'forced' | 'off';
	username: string;
	/** `admin`, `manager`, `user`, or a role this build does not know. */
	role: string;
	disabled: boolean;
	pwd_ver: number;
	created_at: number;
	/** Per-user playback limits (D-042); absent means unrestricted. */
	playback?: UserPlaybackPolicy;
	/** Public face of the account (D-086). */
	profile?: UserProfile;
	/** Allowed library ids; absent means every library, `[]` means none. */
	libraries?: string[];
	/** Highest audience level this account may see (`mature` when omitted). */
	max_audience?: Audience;
}

/** internal/auth.Profile (profile.go). */
export interface UserProfile {
	display_name?: string;
	bio?: string;
	avatar: {
		/** '' = initials, 'mascot' = a pre-made mascot, 'upload' = the user's picture. */
		kind?: '' | 'mascot' | 'upload';
		mascot?: string;
		/** Changes with every new picture; part of the image URL for caching. */
		version?: number;
	};
}

/** internal/auth.PlaybackPolicy (auth.go). */
export interface UserPlaybackPolicy {
	allow_video_transcode?: boolean;
	allow_audio_transcode?: boolean;
	allow_remux?: boolean;
	max_bitrate_kbps?: number;
	max_streams?: number;
	subtitle_mode?: SubtitleMode;
}

/** gateway handleSetupStatus. */
export interface SetupStatus {
	setup_required: boolean;
}

/** gateway handleLogin. */
export interface LoginResponse {
	token: string;
}

/** core.BindingView (composition.go) as returned by /api/plugins. */
export interface BindingView {
	capability: string;
	mode: 'exactly-one' | 'ordered-many' | 'first-accepted' | 'merge-many' | 'fan-out' | string;
	providers: string[];
	generation: number;
	/** D-285: what the job is, in one sentence, when the server can say. */
	summary?: string;
}

/** core.Event (registry.go). */
export interface RegistryEvent {
	at: number;
	kind: string;
	capability?: string;
	provider?: string;
	generation?: number;
	detail?: string;
}

/** core.ProviderInfo (registry.go). */
export interface ProviderInfo {
	id: string;
	capabilities: string[];
	healthy: boolean;
	/** One line the provider wants the operator to read (D-300); absent when it has none. */
	notice?: string;
}

/** gateway handlePlugins. */
export interface PluginsInfo {
	composition: BindingView[];
	providers: string[];
	provider_info: ProviderInfo[];
	events: RegistryEvent[];
}

/** gateway handleSwap error body (409 stale-generation, 422 unhealthy). */
export interface SwapResult {
	generation: number;
	composition: BindingView[];
}

export interface SwapErrorBody {
	error: string;
	code?: string;
	generation?: number;
}

export interface EnrichmentBatch {
	items: Enrichment[];
}
/** gateway linkView (list.go): a linked external list account, token-free. */
export interface LinkedAccountView {
	platform: string;
	remote_user_id: string;
	remote_username: string;
	linked_at: number;
	last_sync_at?: number;
	last_sync_error?: string;
	entry_count: number;
	token_expires_at?: number;
	token_expired?: boolean;
	/** Push finished episodes and chapters back to the platform (on for a new link, D-288). */
	scrobble: boolean;
	/** The last write lain made to the platform, good or failed. */
	last_push?: LinkPush;
}

/** One write lain made to a list platform (D-288). */
export interface LinkPush {
	at: number;
	remote_id: string;
	title: string;
	progress?: number;
	status?: string;
	/** `scrobble` (watching or reading) or `edit` (a title page's quick action). */
	via: string;
	/** The stable code of a failed write. */
	error?: string;
}

/** GET /api/me/links. */
export interface LinksResponse {
	links: LinkedAccountView[];
}

/** GET /api/me/links/{platform}/authorize. */
export interface AuthorizeResponse {
	url: string;
}

/** POST /api/me/links/{platform}/sync. */
export interface ListSyncStats {
	upserted: number;
	removed: number;
}

export interface SyncResponse {
	status: string;
	stats: ListSyncStats;
}

/** internal/contracts.ListEntry (list.go): one tracked media row. */
export interface ListEntry {
	id: string;
	user_id: string;
	platform: string;
	remote_id: string;
	media_type: string;
	format?: string;
	title: string;
	cover?: string;
	status: string;
	progress: number;
	progress_total?: number;
	progress_volumes?: number;
	score?: number;
	repeat?: number;
	notes?: string;
	started_at?: string;
	completed_at?: string;
	updated_at: number;
	alt_titles?: string[];
	/** When lain last wrote this entry to the platform. */
	pushed_at?: number;
	/** The stable code of the last write that failed. */
	push_error?: string;
	/** The library title this entry is (D-288); absent when the library lacks it. */
	item_id?: string;
	matched_by?: 'id' | 'title';
}

/** PUT /api/list/{platform}/{remote_id}: absent fields stay as they are. */
export interface ListEntryPatch {
	status?: string;
	progress?: number;
	progress_volumes?: number;
	/** 0..10; 0 clears it. */
	score?: number;
	/** The library title a new entry is made from. */
	item_id?: string;
}

/** One linked platform's view of a title (GET /api/items/{id}/tracking). */
export interface TitleTrack {
	platform: string;
	remote_id: string;
	matched_by?: 'id' | 'title';
	scrobble: boolean;
	entry?: ListEntry;
}

/** GET /api/list. */
export interface ListResponse {
	entries: ListEntry[];
}

/** GET /api/admin/settings/integrations: per-platform OAuth state. */
export interface IntegrationPlatform {
	client_id: string;
	secret_set: boolean;
	callback_url: string;
}

export interface IntegrationsResponse {
	platforms: Record<string, IntegrationPlatform>;
}

/** Public semantic palette resolved from the server host's Omarchy theme. */
export interface ThemePalette {
	source: 'omarchy' | 'default';
	mode: 'dark' | 'light';
	background: string;
	surface: string;
	surface_hover: string;
	surface_active: string;
	foreground: string;
	muted: string;
	line: string;
	accent: string;
	accent_hover: string;
	accent_foreground: string;
	danger: string;
	danger_foreground: string;
	success: string;
	warning: string;
}

/** One page of a comic or manga archive (internal/contracts/comic.go). */
export interface ReaderPageInfo {
	index: number;
	mime: string;
	size: number;
	/** 0 when the server could not read the image header. */
	width: number;
	height: number;
}

/** GET /api/items/{id}/pages: the page index plus the kind's default direction. A PDF book (D-306) is read through it too: `format` is `pdf` and page sizes are in points. */
export interface ReaderView {
	kind: 'comic' | 'manga' | 'book';
	format: string;
	direction: 'rtl' | 'ltr';
	pages: ReaderPageInfo[];
	/** The archive's own ComicInfo.xml, when it has one. */
	info?: ComicInfo;
}

export interface ComicInfo {
	title?: string;
	series?: string;
	number?: string;
	volume?: number;
	count?: number;
	summary?: string;
	year?: number;
	writer?: string;
	artist?: string;
	publisher?: string;
	genres?: string[];
	language?: string;
	age_rating?: string;
	direction?: 'rtl' | 'ltr';
}

export type DownloadState = 'queued' | 'running' | 'paused' | 'done' | 'failed' | 'canceled';

/** One server-side download (internal/downloads.Job). */
export interface DownloadJob {
	id: string;
	url: string;
	library_id?: string;
	dir: string;
	name: string;
	path?: string;
	state: DownloadState;
	bytes: number;
	/** -1 or 0 while the origin has not said. */
	total: number;
	code?: string;
	error?: string;
	/** Consecutive transient failures; a queued job with retry_at waits to retry. */
	attempts?: number;
	retry_at?: number;
	created_at: number;
	updated_at: number;
	finished_at?: number;
}

export interface DownloadSettings {
	dir: string;
	/** 0 = no budget. */
	max_bytes: number;
	/** 0 = no free-space floor. */
	min_free_bytes: number;
	concurrency: number;
	keep_finished_days: number;
	/** Transient failures retried with backoff before a job fails; 0 disables. */
	max_retries: number;
}

export interface DownloadUsage {
	used_bytes: number;
	max_bytes: number;
	/** -1 when the server cannot tell. */
	free_bytes: number;
	min_free_bytes: number;
}

export interface DownloadsView {
	jobs: DownloadJob[];
	usage: DownloadUsage;
	settings: DownloadSettings;
}

export interface DownloadCleanup {
	parts: number;
	records: number;
	freed_bytes: number;
}

/** GET /api/items/{id}/book (D-306): what a book is and how to read it. */
export interface BookManifest {
	/** The file's own format. */
	format: 'epub' | 'pdf' | 'mobi' | 'azw3' | string;
	/** `reflowable`: chapters (EPUB, MOBI, AZW3); `pages`: a PDF read through /pages. */
	layout: 'reflowable' | 'pages' | string;
	title: string;
	authors?: string[];
	language?: string;
	publisher?: string;
	description?: string;
	subjects?: string[];
	published?: string;
	direction: 'ltr' | 'rtl';
	chapters?: BookChapter[];
	toc?: BookTocEntry[];
	/** Virtual pages of 1024 characters (reflowable) or real pages. */
	pages: number;
	count_rule?: string;
	warnings?: string[];
}

export interface BookChapter {
	index: number;
	chars: number;
	linear: boolean;
}

export interface BookTocEntry {
	title: string;
	/** Chapter index, or -1. */
	chapter: number;
	anchor?: string;
	/** Page index (PDF), or -1. */
	page: number;
	children?: BookTocEntry[];
}
