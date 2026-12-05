<script lang="ts">
	import { leavePlayback } from '$lib/navigation/return';
	import { onDestroy, onMount, tick, untrack } from 'svelte';
	import { goto } from '$app/navigation';
	import { Slider } from 'bits-ui';
	import Hls from 'hls.js';
	import ArrowLeft from '@lucide/svelte/icons/arrow-left';
	import Settings from '@lucide/svelte/icons/settings';
	import X from '@lucide/svelte/icons/x';
	import Maximize from '@lucide/svelte/icons/maximize';
	import Minimize from '@lucide/svelte/icons/minimize';
	import Pause from '@lucide/svelte/icons/pause';
	import Play from '@lucide/svelte/icons/play';
	import RotateCcw from '@lucide/svelte/icons/rotate-ccw';
	import SkipBack from '@lucide/svelte/icons/rotate-ccw';
	import SkipForward from '@lucide/svelte/icons/rotate-cw';
	import NextEpisode from '@lucide/svelte/icons/skip-forward';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import Volume1 from '@lucide/svelte/icons/volume-1';
	import Volume2 from '@lucide/svelte/icons/volume-2';
	import VolumeX from '@lucide/svelte/icons/volume-x';
	import type {
		CatalogItem,
		PlaybackOptions,
		PlaybackPlan,
		Progress,
		TranscodeDelivery,
		TranscodeStatus
	} from '$lib/api/types';
	import { api } from '$lib/api';
	import { newViewerId } from '$lib/api/playback';
	import type { StoryboardLayout } from '$lib/api/thumbnail';
	import { session } from '$lib/auth/session.svelte';
	import Modal from '$lib/components/primitives/Modal.svelte';
	import Keyboard from '@lucide/svelte/icons/keyboard';
	import PanelRightClose from '@lucide/svelte/icons/panel-right-close';
	import PanelRightOpen from '@lucide/svelte/icons/panel-right-open';
	import IconButton from '$lib/components/primitives/IconButton.svelte';
	import ExternalPlayers from './ExternalPlayers.svelte';
	import CueOverlay from './CueOverlay.svelte';
	import { nativeCueBoxMovable } from '$lib/player/cue-overlay';
	import { defaultAudioStream, resolveTracks, trackName, trackPreferences } from '$lib/player/track-language';
	import { offeredQualities } from '$lib/player/quality-ladder';
	import { embeddedChoice, sidecarIndex, sidecarLabel, sidecarValue, toggledSubtitle, type SidecarTrack } from '$lib/player/sidecars';
	import Spinner from '$lib/components/primitives/Spinner.svelte';
	import { prefs } from '$lib/auth/storage';
	import { isCompleted } from '$lib/utilities/progress';
	import { reportCopyCodecs } from '$lib/utilities/capabilities';
	import { ProgressReporter, type ProgressSnapshot } from '$lib/utilities/progress-reporter';
	import { elapsedSince, formatTime } from '$lib/utilities/format';
	import { isTypingTarget } from '$lib/utilities/guards';
	import { EFFECT_PRESETS, loadEffectsPolicy, resolveEffect, serverEffectFor, type EffectPreset, type EffectRenderer } from '$lib/player/effects-policy';
	import { episodeLabel } from '$lib/utilities/grouping';
	import {
		SKIP_CHOICES,
		loadSkip,
		loadSubtitleBackground,
		loadSubtitleSize,
		loadTitleTracks,
		saveSkip,
		saveSubtitleBackground,
		saveSubtitleSize,
		saveTitleTrack,
		type SubtitleBackground,
		type SubtitleSize
	} from '$lib/player/player-prefs';
	import { i18n, t } from '$lib/i18n';
	import { detectBrowserProfile, type BrowserProfile, type RendererBackend } from '$lib/player/browser-profile';
	import { VideoRenderer } from '$lib/player/webgpu/engine';
	import type { WebGLAnime4KRenderer } from '$lib/player/webgl/engine';
	import { PASSTHROUGH_PASS } from '$lib/player/webgpu/shaders';
	import { ANIME4K_DOG_X2 } from '$lib/player/webgpu/packs/anime4k';
	import { bandAspect, lockFor, nextTurn, ORIENTATIONS, orientationOf, shownAspect, TURNS, turnOf, turnStyle, type Orientation, type Turn } from '$lib/player/orientation';

	let {
		item,
		plan,
		initialProgress,
		onFinished,
		next = null,
		episodes = null
	}: {
		item: CatalogItem;
		plan: PlaybackPlan;
		initialProgress: Progress | null;
		/** Fired once playback reaches the end of the file. */
		onFinished?: () => void;
		/** The episode after this one, if any: a button in the bar and Shift+N go to it. */
		next?: { label: string; go: () => void } | null;
		/**
		 * The episode list: E and a bar button show or hide it. `overlay` when
		 * it opens as a drawer over the picture, which Escape also closes.
		 */
		episodes?: { shown: boolean; toggle: () => void; overlay?: boolean } | null;
	} = $props();

	const RATES = [0.5, 0.75, 1, 1.25, 1.5, 2];
	const HIDE_DELAY_MS = 2600;
	// How long a direct play has to prove a decoded picture (D-058).
	const FRAME_PROOF_MS = 3200;

	let container = $state<HTMLDivElement | null>(null);
	let video = $state<HTMLVideoElement | null>(null);
	let webgpuCanvas = $state<HTMLCanvasElement | null>(null);
	let webglCanvas = $state<HTMLCanvasElement | null>(null);
	let browserProfile = $state<BrowserProfile | null>(null);
	let gpuRenderer: VideoRenderer | WebGLAnime4KRenderer | null = null;
	let rendererActive = $state(false);
	let rendererBackend = $state<'WebGPU' | 'WebGL2' | null>(null);
	let rendererGeneration = 0;
	let selectedEffect = $state<EffectPreset>('off');
	let effectError = $state<string | null>(null);
	let effectManual = false;
	// Effects render on the server by default (most devices cannot run
	// Anime4K); the viewer can ask for this device's GPU instead (D-274).
	// serverEffect is the preset the server renders: '' while the device
	// does, or when the server does not offer that preset, and then the
	// device renders it after all.
	let renderOn = $state<EffectRenderer>('server');
	const rendererPasses = $derived(
		selectedEffect === 'anime4k-dog-x2' ? ANIME4K_DOG_X2 : [PASSTHROUGH_PASS]
	);
	const computeMode = $derived(
		selectedEffect === 'anime4k-a' || selectedEffect === 'anime4k-aa' || selectedEffect === 'anime4k-lite'
			? selectedEffect : undefined
	);

	async function applyEffectDefault(): Promise<void> {
		if (!session.user || effectManual) return;
		const policy = loadEffectsPolicy(session.user.id);
		renderOn = policy.renderOn ?? 'server';
		let libraries: Awaited<ReturnType<typeof api.libraries.list>> = [];
		try {
			libraries = await api.libraries.list();
		} catch (error) {
			console.warn('[lain-player] library-specific effect defaults unavailable', error);
			effectError = t('player.settings.effectDefaultsFailed', { reason: error instanceof Error ? error.message : String(error) });
		}
		if (effectManual) return;
		const library = libraries.find((entry) => entry.id === item.library_id);
		const stream = (plan.streams ?? []).find((entry) => entry.type === 'video');
		selectedEffect = resolveEffect(policy, {
			libraryId: item.library_id,
			libraryType: library?.type ?? '',
			streamIndex: stream?.index ?? 0,
			height: stream?.height ?? 0
		});
	}

	let playing = $state(false);
	let waiting = $state(false);
	let ended = $state(false);
	let currentTime = $state(0);
	let duration = $state(0);
	// The buffered range in the source timeline, so a session that starts
	// partway in paints its ready region where it actually is.
	let bufferedStart = $state(0);
	let bufferedEnd = $state(0);
	let volume = $state(prefs.getNumber('player.volume', 1));
	let muted = $state(prefs.getBool('player.muted', false));
	let rate = $state(prefs.getNumber('player.rate', 1));
	let fullscreen = $state(false);
	let fullscreenNotice = $state<string | null>(null);
	let controlsVisible = $state(true);
	let settingsOpen = $state(false);
	// The stage's height: stacked on an upright phone it starts at the top of
	// the page, so the settings panel under it has the rest of the screen.
	let stageHeight = $state(0);
	// When a tap outside closed the stacked panel: that tap's click is not passed on.
	let dismissedAt = 0;
	// The keys, listed on `?` (the reader does the same).
	let keysOpen = $state(false);
	let settingsButton = $state<HTMLButtonElement | null>(null);
	$effect(() => {
		if (settingsOpen) void tick().then(() => chromeTailEl?.querySelector<HTMLSelectElement>('select')?.focus());
	});
	// The chrome's own elements. The reveal zones are measured from these, so
	// the layout decides where the pointer may wake the chrome instead of a
	// hardcoded height that another palette, viewport or font would break.
	let headerEl = $state<HTMLElement | null>(null);
	let chromeTailEl = $state<HTMLElement | null>(null);
	let chromeFootEl = $state<HTMLElement | null>(null);
	// Subtitles sit on the picture's bottom edge, which is where the control
	// bar is drawn: while it shows, the browser's cues move up by its height
	// (less its transparent fade) instead of being drawn under the buttons.
	let footHeight = $state(0);
	/*
	 * How the player is held and pointed at. A touch screen gets the phone
	 * players' pattern: play and the two skips in the middle of the picture,
	 * the bar keeps the rest. A mouse gets the bar's play and nothing on the
	 * picture: both at once was two play buttons on one paused frame. An
	 * upright phone (not full screen) stacks the bands: the picture under
	 * the top bar, the deck under the picture, so neither covers a frame
	 * that small.
	 */
	let coarse = $state(false);
	let upright = $state(false);
	$effect(() => {
		const touch = window.matchMedia('(pointer: coarse)');
		const tall = window.matchMedia('(max-width: 767px) and (orientation: portrait)');
		const sync = (): void => {
			coarse = touch.matches;
			upright = tall.matches;
		};
		sync();
		touch.addEventListener('change', sync);
		tall.addEventListener('change', sync);
		return () => {
			touch.removeEventListener('change', sync);
			tall.removeEventListener('change', sync);
		};
	});
	const stacked = $derived(upright && !fullscreen);
	// Stacked, the deck is under the picture: nothing to lift the cues over.
	const cueLift = $derived(controlsVisible && !stacked ? Math.max(0, footHeight - 32) : 0);
	// Firefox cannot move its own cue box (see nativeCueBoxMovable): there the
	// player draws the cues, as it does over the GPU renderer's canvas.
	const cueBoxMovable = nativeCueBoxMovable();
	let scrubbing = $state(false);
	let scrubValue = $state(0);
	// True only between pointerdown and pointerup on the seek row. Used to
	// tell a real drag from a stray `onValueChange` echo (see below).
	let seekEngaged = $state(false);
	let error = $state<string | null>(null);
	let resumedFrom = $state(0);
	let showResume = $state(false);
	let transcodeReady = $state(false);
	let preparingTranscode = $state(false);
	let transcodeSession = $state('');
	// The viewer id (D-281) this player started or joined transcodeSession
	// with; empty while it holds nothing (a cached session it only adopted).
	// Sessions are shared by everyone asking for the same options, so a
	// release names the hold it ends: the server stops the session only when
	// no other viewer holds it. Every start makes a fresh id, so the release
	// of a session this player leaves can never end the hold its next start
	// placed on the same session (a rebuild with unchanged options, or two
	// starts racing), whichever request the server sees first.
	let transcodeViewer = '';
	// Hybrid fast-start for server-rendered effects: an effect session
	// needs a couple of seconds before its first segment exists. Beside it
	// the player starts a plain lane — same file, same start position, same
	// zero-based timeline, only without the effect — a remux or fast
	// hardware encode that opens first. Playback starts on the plain lane
	// and swaps to the effect lane in place once it opens; the clock never
	// moves, because both timelines start at baseOffset. The lane is
	// best-effort: when it cannot start or fails, the viewer simply waits
	// for the effect session as before.
	let fastLane = $state('');
	let fastLaneViewer = '';
	let playingFastLane = $state(false);
	// The session the media element is attached to: the fast lane while a
	// hybrid start plays it, otherwise the effect/plain session.
	const activeSession = $derived(playingFastLane && fastLane ? fastLane : transcodeSession);
	let transcodeError = $state<string | null>(null);
	let prepareProgress = $state(0);
	let prepareStartedAt = $state(0);
	let nowMs = $state(Date.now());
	let hasSubtitle = $state(false);
	let selectedAudio = $state('');
	let selectedSubtitle = $state('');
	// Subtitle files next to the media (A-29); menu values 'sc:<n>'.
	let sidecars = $state<SidecarTrack[]>([]);
	let trackEl = $state<HTMLTrackElement | null>(null);
	// A sidecar that fails to load makes the renderer yield to native video
	// (D-059's original degradation, kept for cue-overlay rendering D-082).
	let trackFailed = $state(false);
	let subtitleBg = $state<SubtitleBackground>(loadSubtitleBackground());
	let subtitleSize = $state<SubtitleSize>(loadSubtitleSize());
	const subtitleBgClass = $derived(subtitleBg === 'box' ? 'subtitles-bg-box' : 'subtitles-bg-none');
	const subtitleSizeClass = $derived(
		subtitleSize === 'small'
			? 'subtitles-size-small'
			: subtitleSize === 'large'
				? 'subtitles-size-large'
				: 'subtitles-size-medium'
	);

	function setSubtitleBg(val: SubtitleBackground): void {
		subtitleBg = val;
		saveSubtitleBackground(val);
	}

	function setSubtitleSize(val: SubtitleSize): void {
		subtitleSize = val;
		saveSubtitleSize(val);
	}
	let languageMetadataKnown = $state(false);
	// v3 session state (D-042): delivery actually used, the quality the
	// viewer picked, why the server transcodes, and the hls.js instance.
	let playbackOptions = $state<PlaybackOptions | null>(null);
	const serverEffect = $derived(serverEffectFor(renderOn, selectedEffect, playbackOptions?.effects));
	let appliedServerEffect: string = '';
	let selectedQuality = $state('');
	let delivery = $state<TranscodeDelivery | ''>('');
	let transcodeReasons = $state<string[]>([]);
	// baseOffset is the source position the current session starts at (a
	// resume/seek). The session's own timeline is zero-based, so the
	// displayed clock and the progress report add it back.
	let baseOffset = $state(0);
	// seekTarget is the position a rebuild is preparing from, so the overlay
	// can say "seeking" instead of telling the first-play story.
	let seekTarget = $state(0);
	let hls: Hls | null = null;
	// Set on unmount so a late status/attach continuation cannot create an
	// Hls instance after destroyHLS() has already run.
	let destroyed = false;
	// A direct plan is a claim until a picture exists. A browser can open
	// the container, report no error, advance the clock and decode nothing
	// (measured: HEVC in Matroska paints zero frames at a 0x0 video size),
	// so a direct play is on probation: without a picture in time the
	// player switches to the prepared path instead of leaving a black
	// rectangle (D-058). forcedTranscode is that switch, and `mode` — never
	// `plan.mode` — is what the rest of this component asks.
	let forcedTranscode = $state(false);
	let directFallbackNote = $state(false);
	let frameCheck: ReturnType<typeof setTimeout> | null = null;
	// An HEVC source is copied into the session when this browser says it
	// decodes HEVC (D-273). That is a claim too: hevcCopied marks a session
	// carrying the copy, and a decode failure on one sets hevcCopyRefused
	// and rebuilds it as an H.264 encode instead of ending in an error.
	let hevcCopied = false;
	let hevcCopyRefused = false;
	const mode = $derived(forcedTranscode ? 'transcode' : plan.mode);

	const audioTracks = $derived((plan.streams ?? []).filter((s) => s.type === 'audio'));
	// The ladder up to the file's own size, on both sides: a 2160p rung
	// changes nothing for a 360p file, and a 1920x800 film keeps 1080p.
	const sourceVideo = $derived((plan.streams ?? []).find((s) => s.type === 'video'));
	const qualities = $derived(
		offeredQualities(playbackOptions?.qualities ?? [], sourceVideo?.width, sourceVideo?.height)
	);
	const subtitleTracks = $derived(
		(plan.streams ?? []).filter((s) => s.type === 'subtitle' && s.convertible)
	);
	// The embedded stream part of the choice ('' when off or a sidecar),
	// and the chosen sidecar (null when embedded or off).
	const embeddedSubtitle = $derived(embeddedChoice(selectedSubtitle));
	const chosenSidecar = $derived(sidecarIndex(selectedSubtitle));
	const selectedSubtitleLanguage = $derived(
		chosenSidecar !== null
			? (sidecars.find((s) => s.index === chosenSidecar)?.language ?? 'und')
			: (subtitleTracks.find((s) => String(s.index) === embeddedSubtitle)?.language ?? 'und')
	);
	// Transcode sessions serve the sidecar the session prepared; direct
	// play asks the server to extract the selected track on the fly.
	// A sidecar file is source-timed; in a transcode the server shifts it
	// back to the session's zero (baseOffset), as it does the extracted track.
	const subtitleSrc = $derived(
		chosenSidecar !== null
			? api.playback.sidecarUrl(item.id, session.token, chosenSidecar, mode === 'transcode' ? baseOffset : 0)
			: mode === 'transcode' && transcodeReady && hasSubtitle && transcodeSession
				? api.playback.subtitleUrl(item.id, session.token, activeSession)
				: mode !== 'transcode' && embeddedSubtitle !== ''
					? api.playback.streamSubtitleUrl(item.id, session.token, Number(embeddedSubtitle))
					: undefined
	);

	let hideTimer: ReturnType<typeof setTimeout> | null = null;
	let resumeTimer: ReturnType<typeof setTimeout> | null = null;
	let resumeApplied = false;
	let transcodeAbort: AbortController | null = null;

	const streamSrc = $derived(
		mode === 'transcode' && delivery === 'hls'
			? undefined
			: mode === 'transcode' && !transcodeReady
				? undefined
				: mode === 'transcode'
					? api.playback.transcodeUrl(item.id, session.token, transcodeSession)
					: api.playback.streamUrl(item.id, session.token)
	);
	// The episode by name as well as its show: the bar said only "Paper Moon
	// Station", so which episode was playing could be read only off the list.
	const title = $derived(item.episode > 0 ? `${item.title} · ${episodeLabel(item)}` : item.title);
	// Only a file with a video track can prove itself with a picture:
	// audio-only direct play has no frame to wait for.
	const expectsVideo = $derived((plan.streams ?? []).some((s) => s.type === 'video'));

	/*
	 * How long the media really is, from the plan's probe (D-057). 0 means
	 * the server did not probe, so the element's own duration is all we
	 * have. This is what makes the seek bar span the episode under HLS: an
	 * EVENT playlist lists only the segments ffmpeg has written, so hls.js
	 * sets the MediaSource duration to the produced edge.
	 */
	const sourceDuration = $derived(
		plan.duration_sec && plan.duration_sec > 0 ? plan.duration_sec : 0
	);
	const totalDuration = $derived(sourceDuration > 0 ? sourceDuration : duration);
	// What the current session still has to produce, in its own timeline.
	const sessionDuration = $derived(
		sourceDuration > 0 ? Math.max(0, sourceDuration - baseOffset) : 0
	);

	function resumePosition(): number {
		if (!initialProgress || initialProgress.completed) return 0;
		return initialProgress.position_sec >= 5 ? initialProgress.position_sec : 0;
	}

	function snapshot(): ProgressSnapshot {
		const el = video;
		const pos = (el?.currentTime ?? 0) + baseOffset;
		const dur = el?.duration && Number.isFinite(el.duration) ? el.duration + baseOffset : 0;
		return { position_sec: pos, duration_sec: dur, completed: isCompleted(pos, dur) };
	}

	/*
	 * Bounded writes: timeupdate only proposes a snapshot; the reporter
	 * decides. Lifecycle transitions force an immediate write, and a
	 * failed write is kept for the next attempt instead of surfacing.
	 */
	const reporter = new ProgressReporter(
		(snap) => api.progress.put(item.id, snap).then(() => undefined),
		{
			onError: (err) => {
				if (import.meta.env.DEV) console.warn('[lain-player] progress write failed', err);
			}
		}
	);

	/*
	 * Progress is what was watched: nothing is written until the picture has
	 * actually played in this session. Opening a finished title (its player
	 * starts at 0:00) and leaving used to write "0:00, not finished" over
	 * "finished", which un-watched it and put it back in Continue.
	 */
	let watched = false;

	function persistNow(): void {
		if (!watched) return;
		const snap = snapshot();
		if (snap.duration_sec <= 0) return;
		void api.progress.put(item.id, snap, { keepalive: true }).catch(() => {
			// The page is going away; there is no UI left to inform.
		});
	}

	function onPageHide(): void {
		if (document.visibilityState === 'hidden') persistNow();
	}

	onMount(() => {
		// The account's audio and subtitle preferences (D-280); what was
		// picked for this title last time wins over them.
		const trackPrefs = trackPreferences(session.user);
		const remembered = loadTitleTracks(item.title);
		const choice = resolveTracks(plan.streams ?? [], trackPrefs, remembered);
		languageMetadataKnown = choice.metadataKnown;
		selectedAudio = choice.audioIndex === undefined ? '' : String(choice.audioIndex);
		selectedSubtitle = choice.subtitleIndex === undefined ? '' : String(choice.subtitleIndex);
		lastEmbedded = embeddedChoice(selectedSubtitle);
		// Native browser direct play cannot select an embedded audio track.
		// When several exist and a preferred one was found, the existing
		// transcode session can select it by stream index.
		if (mode === 'direct' && choice.audioMatches && audioTracks.length > 1) {
			forcedTranscode = true;
		}
		void api.playback
			.sidecars(item.id)
			.then((res) => {
				sidecars = res.sidecars;
				// The same rule over the files too, when nothing embedded was
				// chosen and the viewer has not picked yet.
				if (selectedSubtitle !== '' || subtitlePicked) return;
				const pick = resolveTracks(plan.streams ?? [], trackPrefs, remembered, sidecars).sidecarIndex;
				if (pick !== undefined) selectedSubtitle = sidecarValue(pick);
			})
			.catch(() => undefined); // no sidecars: embedded tracks only
		void detectBrowserProfile().then((profile) => { browserProfile = profile; });
		void applyEffectDefault();
		window.addEventListener('pagehide', onPageHide);
		document.addEventListener('visibilitychange', onPageHide);
		void loadPlaybackOptions();
		if (mode === 'transcode') {
			transcodeSession = plan.session ?? '';
			transcodeReasons = plan.reasons ?? [];
			// The plan's session is the default one with the account's
			// preferred audio (D-280): it fits when no embedded subtitle and no
			// remembered audio asks for another.
			if (plan.state === 'ready' && embeddedChoice(selectedSubtitle) === '' && remembered.audio === undefined) {
				// A cached session was produced from the start of the source.
				void adoptReadySession();
			} else {
				// Start a fresh session at the saved position so a resume does
				// not re-encode from the beginning.
				baseOffset = resumePosition();
				void prepareTranscode();
			}
		} else {
			transcodeReady = true;
			startFrameProof();
		}
		return () => {
			window.removeEventListener('pagehide', onPageHide);
			document.removeEventListener('visibilitychange', onPageHide);
		};
	});

	onDestroy(() => {
		destroyed = true;
		stopRenderer();
		persistNow();
		if (hideTimer) clearTimeout(hideTimer);
		if (resumeTimer) clearTimeout(resumeTimer);
		if (frameCheck) clearTimeout(frameCheck);
		transcodeAbort?.abort();
		destroyHLS();
		releaseFastLane();
		releaseSession();
	});

	/*
	 * Leaving the player for good releases its session. One still being
	 * produced that nobody else watches is stopped by the server: coming
	 * back starts a new session at the saved position, and left running,
	 * the throttle pauses it once it is ahead of a viewer who is gone,
	 * and it holds one of the server's few runners (max_concurrent) until
	 * the idle timeout, two minutes, while the next title waits queued
	 * behind it. Another tab or device on the same session keeps it, and
	 * a finished session stays: it is the cache a replay attaches to
	 * (D-281). The server decides both, so there is no state to ask first.
	 */
	function releaseSession(): void {
		releaseTranscode(transcodeSession, transcodeViewer);
	}

	// Without a viewer the server would stop the session for everyone, so a
	// session this player holds nothing on is left alone.
	function releaseTranscode(sid: string, viewer: string): void {
		if (!sid || !viewer) return;
		void api.playback.releaseTranscode(item.id, sid, viewer).catch(() => undefined);
	}

	/* ---------------------------------------------------------------- */
	/* optional WebGPU presentation layer                                */
	/* ---------------------------------------------------------------- */

	function stopRenderer(): void {
		rendererGeneration++;
		gpuRenderer?.stop();
		gpuRenderer = null;
		rendererActive = false;
		rendererBackend = null;
	}

	// The browser media engine remains authoritative. The browser profile sets
	// backend order, but each renderer must pass its own capability and frame
	// checks before it can replace native video.
	$effect(() => {
		const el = video;
		const gpuCanvas = webgpuCanvas;
		const glCanvas = webglCanvas;
		const profile = browserProfile;
		const ready = transcodeReady;
		const passes = rendererPasses;
		const mode = computeMode;
		const onServer = serverEffect !== '';
		if (!el || !gpuCanvas || !glCanvas || !profile || !ready || trackFailed || selectedEffect === 'off' || onServer) {
			stopRenderer();
			return;
		}

		const generation = ++rendererGeneration;
		let cancelled = false;
		const current = () => !cancelled && generation === rendererGeneration;
		const activeChange = (backend: RendererBackend) => (active: boolean) => {
			if (!current()) return;
			rendererActive = active;
			rendererBackend = active ? (backend === 'webgpu' ? 'WebGPU' : 'WebGL2') : null;
			if (active) effectError = null;
		};
		const failure = (backend: RendererBackend) => (reason: string) => {
			if (!current()) return;
			gpuRenderer = null;
			rendererActive = false;
			rendererBackend = null;
			effectError = reason;
			if (import.meta.env.DEV) console.warn(`[lain-player] ${backend} renderer disabled`, reason);
		};
		void (async () => {
			const reasons: string[] = [];
			for (const backend of profile.backends) {
				if (!current()) return;
				if (backend === 'webgpu') {
					const result = await VideoRenderer.create({
						video: el, canvas: gpuCanvas, passes, computeMode: mode,
						onActiveChange: activeChange(backend), onFailure: failure(backend)
					});
					if (!current()) { result.renderer?.stop(); return; }
					if (result.renderer) { gpuRenderer = result.renderer; return; }
					reasons.push(`WebGPU: ${result.reason ?? 'unavailable'}`);
				} else {
					const { WebGLAnime4KRenderer } = await import('$lib/player/webgl/engine');
					if (!current()) return;
					const result = WebGLAnime4KRenderer.create({
						video: el, canvas: glCanvas, mode: selectedEffect,
						onActiveChange: activeChange(backend), onFailure: failure(backend)
					});
					if (!current()) { result.renderer?.stop(); return; }
					if (result.renderer) { gpuRenderer = result.renderer; return; }
					reasons.push(`WebGL2: ${result.reason ?? 'unavailable'}`);
				}
			}
			if (current()) effectError = reasons.join('; ');
		})().catch((error: unknown) => {
			if (cancelled || generation !== rendererGeneration) return;
			rendererActive = false;
			rendererBackend = null;
			effectError = error instanceof Error ? error.message : String(error);
			console.warn('[lain-player] video effects initialization failed', error);
		});

		return () => {
			cancelled = true;
			if (generation === rendererGeneration) stopRenderer();
		};
	});

	// While the renderer presents frames the sidecar track goes `hidden`:
	// cues still parse and cuechange fires, but the CueOverlay paints them
	// over the canvas; `showing` restores the native ::cue path (D-082). A
	// rebuilt sidecar element clears the previous track's failure. Firefox
	// takes the overlay path too (cueBoxMovable).
	const cueTrack = $derived(trackEl?.track ?? null);
	const drawCues = $derived((rendererActive || !cueBoxMovable) && !trackFailed);
	let lastTrackEl: HTMLTrackElement | null = null;
	$effect(() => {
		const el = trackEl;
		if (el !== lastTrackEl) {
			lastTrackEl = el;
			trackFailed = false;
		}
		if (!el) return;
		el.track.mode = drawCues ? 'hidden' : 'showing';
	});

	async function loadPlaybackOptions(): Promise<void> {
		try {
			playbackOptions = await api.playback.options();
		} catch {
			// The player still works without the ladder: Auto only.
		}
	}

	// HLS is attached through hls.js (MSE) or the browser's native HLS
	// (Safari); the server-owned playlist is the only URL involved.
	function attachHLS(): void {
		const el = video;
		if (!el || !activeSession) return;
		const url = api.playback.hlsUrl(item.id, session.token, activeSession, 'index.m3u8');
		destroyHLS();
		if (Hls.isSupported()) {
			// A session's timeline starts where the viewer is (start_sec), so
			// play starts at its 0. Left to itself hls.js reads the growing
			// playlist (no ENDLIST yet) as live and starts near its edge: a
			// fast session, such as an audio switch that copies the video,
			// had an hour written by then and the viewer landed an hour on.
			hls = new Hls({ enableWorker: true, startPosition: 0 });
			let mediaRecoveries = 0;
			hls.on(Hls.Events.ERROR, (_event, data) => {
				if (!data.fatal) return;
				// One media recovery is the documented remedy; a second fatal
				// media error means the stream is broken, so report it instead
				// of looping on recoverMediaError forever.
				if (data.type === Hls.ErrorTypes.MEDIA_ERROR && mediaRecoveries < 1) {
					mediaRecoveries++;
					hls?.recoverMediaError();
					return;
				}
				if (data.type === Hls.ErrorTypes.MEDIA_ERROR && refuseHevcCopy()) return;
				error = t('player.error.hlsFailed');
			});
			hls.loadSource(url);
			// hls.js would otherwise set the MediaSource duration to the
			// playlist edge — which is why the bar used to stop at whatever
			// ffmpeg had encoded. Handing it the real length is the supported
			// way (MediaOverrides.duration); endOfStream stays hls.js's call,
			// driven by the playlist's ENDLIST, so this can never end the
			// stream early.
			if (sessionDuration > 0) {
				hls.attachMedia({ media: el, overrides: { duration: sessionDuration } });
			} else {
				hls.attachMedia(el);
			}
		} else if (el.canPlayType('application/vnd.apple.mpegurl')) {
			el.src = url;
		} else {
			error = t('player.error.noHls');
		}
	}

	function destroyHLS(): void {
		hls?.destroy();
		hls = null;
	}

	function delay(ms: number, signal: AbortSignal): Promise<void> {
		return new Promise((resolve, reject) => {
			const timer = setTimeout(resolve, ms);
			signal.addEventListener(
				'abort',
				() => {
					clearTimeout(timer);
					reject(new DOMException('Aborted', 'AbortError'));
				},
				{ once: true }
			);
		});
	}

	// One status reading feeds both the loop and the overlay: the server
	// owns started_at, so a reload never restarts the elapsed story.
	function applyPrepareStatus(status: TranscodeStatus): void {
		prepareProgress = status.progress ?? 0;
		prepareStartedAt = status.started_at || status.queued_at || prepareStartedAt;
		nowMs = Date.now();
		// Extraction can land after the session becomes playable; once
		// reported, the sidecar exists for this session's lifetime.
		if (status.has_subtitle) hasSubtitle = true;
	}

	// A cached session is already prepared; learn its delivery and sidecar
	// from the status instead of restarting preparation. A cached HLS
	// session must be attached through hls.js, not fetched as a
	// progressive MP4 (the gateway rejects that with 409).
	async function adoptReadySession(): Promise<void> {
		if (!transcodeSession) {
			await prepareTranscode();
			return;
		}
		try {
			const status = await api.playback.transcodeStatus(item.id, transcodeSession);
			if (destroyed) return;
			delivery = status.delivery ?? 'progressive';
			hasSubtitle = status.has_subtitle ?? false;
			transcodeReasons = status.reasons ?? transcodeReasons;
			if (delivery === 'hls') attachHLS();
			transcodeReady = true;
		} catch {
			// The cached session is gone: fall back to preparation.
			await prepareTranscode();
		}
	}

	async function prepareTranscode(selection?: {
		audio_stream?: number;
		subtitle_stream?: number;
		quality?: string;
	}): Promise<void> {
		transcodeAbort?.abort();
		releaseFastLane();
		const controller = new AbortController();
		transcodeAbort = controller;
		preparingTranscode = true;
		transcodeError = null;
		prepareProgress = 0;
		prepareStartedAt = Date.now() / 1000;
		nowMs = Date.now();
		try {
			const subtitleStream =
				selection?.subtitle_stream ?? (embeddedSubtitle === '' ? undefined : Number(embeddedSubtitle));
			const viewer = newViewerId();
			const body = {
				quality: (selection?.quality ?? selectedQuality) || undefined,
				audio_stream: selection?.audio_stream ?? (selectedAudio === '' ? undefined : Number(selectedAudio)),
				subtitle_stream: subtitleStream,
				subtitle_mode: ((languageMetadataKnown || chosenSidecar !== null) && embeddedSubtitle === '' ? 'off' : undefined) as
					| 'off'
					| undefined,
				start_sec: baseOffset || undefined,
				video_copy_codecs: copyCodecs(),
				video_effect: serverEffect || undefined,
				viewer
			};
			let status = await api.playback.startTranscode(item.id, body);
			// Left, or replaced by a newer start (a second seek, track or
			// quality change before this one answered), while the start was on
			// its way: onDestroy or the rebuild had no session to release yet,
			// and this player will never attach to it, so its hold is released
			// here instead of keeping a runner busy until the idle timeout.
			if (destroyed || controller.signal.aborted) {
				releaseTranscode(status.session, viewer);
				return;
			}
			// A session that copies the video begins at the keyframe before the
			// asked start, and says where: the clock and the subtitle shift count
			// from there, or they ran seconds ahead of the picture.
			if (status.start_sec !== undefined) baseOffset = status.start_sec;
			// The server answers a request it cannot honour with the plain
			// session and the reason; say it instead of showing nothing.
			if (serverEffect && !(status.reasons ?? []).some((reason) => reason.startsWith('video effect'))) {
				effectError = status.fallback || t('player.settings.effectNotRendered');
			}
			hevcCopied = status.video_direct === true && status.video_codec === 'hevc';
			// A hold this start replaces without a rebuild (Retry after a
			// status poll failed leaves the earlier one in place) ends here.
			// The new hold is already placed, so releasing the old one never
			// stops the session this player goes on to play.
			const replacedSession = transcodeSession;
			const replacedViewer = transcodeViewer;
			transcodeSession = status.session;
			transcodeViewer = viewer;
			if (replacedViewer && replacedViewer !== viewer) releaseTranscode(replacedSession, replacedViewer);
			delivery = status.delivery ?? 'progressive';
			// The lane starts once the effect session is known to need a
			// wait: a cached or already-playable one opens by itself, and the
			// lane would be waste. Progressive output is complete-file, so a
			// lane only makes sense for HLS. A plain lane of these exact
			// options that already runs — the preparation this player started
			// with before the effect choice arrived — is joined, not doubled:
			// the server keys sessions on the options, not the starter.
			if (
				serverEffect &&
				delivery === 'hls' &&
				!status.playable &&
				status.state !== 'ready' &&
				!destroyed &&
				!controller.signal.aborted
			) {
				const laneViewer = newViewerId();
				try {
					const lane = await api.playback.startTranscode(item.id, { ...body, video_effect: undefined, viewer: laneViewer });
					// The lane must share the effect session's timeline: a copy that
					// begins at an earlier keyframe would move the picture at the swap.
					if (destroyed || controller.signal.aborted || (lane.start_sec ?? baseOffset) !== baseOffset) {
						releaseTranscode(lane.session, laneViewer);
					} else {
						fastLane = lane.session;
						fastLaneViewer = laneViewer;
					}
				} catch {
					// The lane is best-effort: without it the viewer simply waits.
				}
			}
			transcodeReasons = status.reasons ?? transcodeReasons;
			// A pending extraction reports nothing yet; the poll loop raises
			// hasSubtitle once the sidecar actually exists (D-082).
			hasSubtitle = status.has_subtitle ?? false;
			applyPrepareStatus(status);
			// The first polls are tight: an HLS effect session opens its
			// first segment in about a second and a half, and every poll
			// interval here is latency the viewer feels. Once it is clear
			// the session is slow the backoff keeps the loop cheap.
			let waitMs = 250;
			// HLS starts playing as soon as the playlist is playable; the
			// progressive path still waits for the complete MP4.
			const pending = () => status.state === 'queued' || status.state === 'running' || status.state === 'idle';
			const wantsMore = () => (delivery === 'hls' ? pending() && !status.playable : pending());
			while (wantsMore()) {
				await delay(waitMs, controller.signal);
				status = await api.playback.transcodeStatus(item.id, transcodeSession, controller.signal);
				applyPrepareStatus(status);
				// The lane is only checked while the effect session still
				// needs time; once that opens, the swap below retires it.
				if (fastLane && !playingFastLane && !status.playable && status.state !== 'ready') {
					let lane: TranscodeStatus | null = null;
					try {
						lane = await api.playback.transcodeStatus(item.id, fastLane, controller.signal);
					} catch {
						lane = null;
					}
					if (lane?.state === 'failed') {
						releaseTranscode(fastLane, fastLaneViewer);
						fastLane = '';
						fastLaneViewer = '';
					} else if (lane && (lane.playable || lane.state === 'ready') && (lane.delivery ?? 'hls') === 'hls') {
						playingFastLane = true;
						attachHLS();
						transcodeReady = true;
						hasSubtitle = lane.has_subtitle ?? hasSubtitle;
					}
				}
				waitMs = Math.min(1500, Math.round(waitMs * 1.4));
			}
			if (destroyed) return;
			if (status.state === 'failed') {
				// A lane already playing is a complete answer to a failed
				// effect session: the viewer watches the plain version and
				// the note says why the enhancement is missing.
				if (playingFastLane) {
					effectError = status.error || t('player.settings.effectNotRendered');
					return;
				}
				throw new Error(status.error || t('player.prepare.failed'));
			}
			if (delivery === 'hls') {
				if (!status.playable && status.state !== 'ready') {
					if (playingFastLane) {
						effectError = status.error || t('player.settings.effectNotRendered');
						return;
					}
					throw new Error(status.error || t('player.prepare.failed'));
				}
				if (playingFastLane) {
					swapToEffectLane();
				} else {
					attachHLS();
				}
				transcodeReady = true;
			} else {
				if (status.state !== 'ready') {
					throw new Error(status.error || t('player.prepare.failed'));
				}
				hasSubtitle = status.has_subtitle ?? hasSubtitle;
				transcodeReady = true;
			}
		} catch (err) {
			if (err instanceof DOMException && err.name === 'AbortError') return;
			transcodeError = err instanceof Error ? err.message : t('player.prepare.failed');
		} finally {
			if (transcodeAbort === controller) {
				preparingTranscode = false;
				transcodeAbort = null;
			}
		}
	}

	// The effect lane is open: drop the plain lane and move the picture to
	// the enhanced session in place. Both timelines start at baseOffset, so
	// restoring the element's clock is the whole position handoff.
	function swapToEffectLane(): void {
		const el = video;
		const at = el?.currentTime ?? 0;
		const resume = el ? !el.paused : true;
		playingFastLane = false;
		releaseTranscode(fastLane, fastLaneViewer);
		fastLane = '';
		fastLaneViewer = '';
		attachHLS();
		if (!el) return;
		if (at > 0.5) {
			el.addEventListener(
				'loadedmetadata',
				() => {
					el.currentTime = at;
					if (resume) void el.play().catch(() => undefined);
				},
				{ once: true }
			);
		} else if (resume) {
			void el.play().catch(() => undefined);
		}
	}

	// A lane that never attached or was replaced goes back to the server:
	// hybrid starts stay cheap exactly because unused lanes never run long.
	function releaseFastLane(): void {
		if (fastLane && fastLaneViewer) releaseTranscode(fastLane, fastLaneViewer);
		fastLane = '';
		fastLaneViewer = '';
		playingFastLane = false;
	}

	function copyCodecs(): string[] | undefined {
		if (hevcCopyRefused) return undefined;
		const codecs = reportCopyCodecs((plan.streams ?? []).find((s) => s.type === 'video'));
		return codecs.length > 0 ? codecs : undefined;
	}

	// The copied HEVC stream did not decode: prepare the encoded version
	// from the viewer's position. True when a rebuild was started.
	function refuseHevcCopy(): boolean {
		if (!hevcCopied || hevcCopyRefused || mode !== 'transcode') return false;
		hevcCopyRefused = true;
		hevcCopied = false;
		void rebuildAt(currentTime);
		return true;
	}

	// A direct-play subtitle choice only swaps the sidecar; a transcode
	// choice rebuilds the session, because the track is baked into it.
	// Only an embedded choice rebuilds a transcode; a sidecar swap is a
	// <track> change in every mode.
	let lastEmbedded = '';
	// The viewer chose subtitles here: late sidecars no longer pick one.
	let subtitlePicked = false;
	function onSubtitleChoice(): void {
		subtitlePicked = true;
		rememberSubtitle();
		if (mode === 'transcode' && embeddedSubtitle !== lastEmbedded) void changeTracks();
		lastEmbedded = embeddedSubtitle;
	}

	// A pick in the menu is kept for this title, so its next part opens
	// with the same language (D-280), as the app does.
	function rememberSubtitle(): void {
		if (selectedSubtitle === '') return saveTitleTrack(item.title, 'subtitle', null);
		const language =
			chosenSidecar !== null
				? sidecars.find((s) => s.index === chosenSidecar)?.language
				: subtitleTracks.find((s) => String(s.index) === embeddedSubtitle)?.language;
		saveTitleTrack(item.title, 'subtitle', language);
	}

	function onAudioChoice(): void {
		// "Default" means the file's default track, which a start without
		// audio_stream no longer gets when the account prefers a language.
		if (selectedAudio === '') {
			const index = defaultAudioStream(plan.streams ?? [], trackPreferences(session.user));
			if (index !== undefined) selectedAudio = String(index);
		}
		saveTitleTrack(item.title, 'audio', audioTracks.find((s) => String(s.index) === selectedAudio)?.language);
		if (mode === 'transcode') void changeTracks();
		// The browser plays a file's default audio and cannot switch it: another
		// track is a session, entered at the viewer's place.
		else if (selectedAudio !== String(audioTracks.find((s) => s.default)?.index ?? audioTracks[0]?.index)) void leaveDirectPlay();
	}

	// A quality is a session too: from direct play, choosing one leaves it;
	// "Original" is the direct play itself.
	function onQualityChoice(): void {
		if (mode === 'transcode') void changeTracks();
		else if (selectedQuality !== '') void leaveDirectPlay();
	}

	async function changeTracks(): Promise<void> {
		// Rebuild the session from the current display position so the swap
		// keeps the viewer's place (the new session's timeline restarts at 0).
		await rebuildAt(currentTime);
	}

	// rebuildAt starts a fresh session whose timeline begins at position,
	// which is how a seek past the produced edge, a quality change and a
	// track change all keep the viewer where they were.
	async function rebuildAt(position: number): Promise<void> {
		if (mode !== 'transcode') return;
		const oldSession = transcodeSession;
		const oldViewer = transcodeViewer;
		destroyHLS();
		releaseFastLane();
		transcodeReady = false;
		resumeApplied = true;
		baseOffset = position;
		releaseTranscode(oldSession, oldViewer);
		// Released: until the new start answers, this player holds nothing.
		transcodeViewer = '';
		try {
			await prepareTranscode({
				audio_stream: selectedAudio === '' ? undefined : Number(selectedAudio),
				subtitle_stream: embeddedSubtitle === '' ? undefined : Number(embeddedSubtitle),
				quality: selectedQuality || undefined
			});
		} finally {
			seekTarget = 0;
		}
		if (video && transcodeReady) {
			video.currentTime = 0;
			currentTime = position;
			void video.play().catch(() => undefined);
		}
	}

	/* ---------------------------------------------------------------- */
	/* first-frame verification (D-058)                                  */
	/* ---------------------------------------------------------------- */

	// decodedPicture is the only honest evidence that a direct play works:
	// `loadedmetadata` and a resolved `play()` both succeed on a file the
	// browser cannot decode. totalVideoFrames is Chromium's; where it is
	// absent the painted size still has to be non-zero.
	function decodedPicture(el: HTMLVideoElement): boolean {
		const frames = (el as HTMLVideoElement & { totalVideoFrames?: number }).totalVideoFrames;
		return el.videoWidth > 0 && (frames === undefined || frames > 0);
	}

	function startFrameProof(): void {
		if (mode !== 'direct' || !expectsVideo) return;
		if (frameCheck) clearTimeout(frameCheck);
		frameCheck = setTimeout(() => {
			frameCheck = null;
			if (video && decodedPicture(video)) return;
			void fallbackToTranscode();
		}, FRAME_PROOF_MS);
	}

	function confirmFrameProof(): void {
		if (!frameCheck) return;
		if (video && decodedPicture(video)) {
			clearTimeout(frameCheck);
			frameCheck = null;
		}
	}

	// fallbackToTranscode is the honesty layer under the capability claim:
	// the browser said it could decode this file and did not. The viewer
	// keeps their place and gets the prepared version, with the reason said
	// out loud instead of a black frame.
	async function fallbackToTranscode(): Promise<void> {
		if (forcedTranscode) return;
		directFallbackNote = true;
		await leaveDirectPlay();
	}

	// A server-rendered effect lives inside a session, so choosing one (or
	// changing it) rebuilds the session at the viewer's position, and a
	// direct play is left for a session first.
	$effect(() => {
		const want = serverEffect;
		if (want === appliedServerEffect) return;
		appliedServerEffect = want;
		untrack(() => {
			if (mode === 'transcode') {
				if (transcodeSession || preparingTranscode) void rebuildAt(currentTime || baseOffset);
			} else if (want && mode === 'direct') {
				void leaveDirectPlay();
			}
		});
	});

	async function leaveDirectPlay(): Promise<void> {
		if (forcedTranscode) return;
		forcedTranscode = true;
		if (frameCheck) clearTimeout(frameCheck);
		frameCheck = null;
		destroyHLS();
		const el = video;
		const at = el && el.currentTime > 1 ? el.currentTime : resumePosition();
		el?.pause();
		// Drop the direct stream before the offset moves, as a rebuild's
		// destroyHLS does. Its pause and timeupdate events run after this
		// function, and read against the new offset its still-current time
		// counted twice: the bar jumped to twice the place, and the forced
		// save on pause kept that (or marked the title watched).
		el?.removeAttribute('src');
		el?.load();
		transcodeReady = false;
		baseOffset = at;
		resumeApplied = true;
		await prepareTranscode();
		if (destroyed || !transcodeReady || !video) return;
		video.currentTime = 0;
		currentTime = at;
		void video.play().catch(() => undefined);
	}

	/* ---------------------------------------------------------------- */
	/* media element events                                              */
	/* ---------------------------------------------------------------- */

	// Play means play: the title page's Play and Autoplay next both open this
	// player, and it used to wait paused for a second press, so Autoplay next
	// counted down into a paused episode. Once per player: a later reload of
	// the source (a track change) keeps whatever the viewer chose since. A
	// browser that refuses (a deep link with no gesture behind it) leaves the
	// big play button, as before.
	let autoStarted = false;
	function autoStart(el: HTMLVideoElement): void {
		if (autoStarted) return;
		autoStarted = true;
		if (el.paused) void el.play().catch(() => undefined);
	}

	function onLoadedMetadata(): void {
		onVideoResize();
		const el = video;
		if (!el || !transcodeReady) return;
		duration = Number.isFinite(el.duration) ? el.duration + baseOffset : 0;
		el.volume = volume;
		el.muted = muted;
		el.playbackRate = rate;
		if (!resumeApplied) {
			resumeApplied = true;
			if (baseOffset > 0) {
				// The session already starts at the resume point.
				resumedFrom = baseOffset;
				showResume = true;
				resumeTimer = setTimeout(() => (showResume = false), 7000);
			} else {
				const resume = resumePosition();
				if (resume > 0 && duration > 0 && resume < duration - 5) {
					el.currentTime = resume;
					resumedFrom = resume;
					showResume = true;
					resumeTimer = setTimeout(() => (showResume = false), 7000);
				}
			}
		}
		autoStart(el);
	}

	function onDurationChange(): void {
		const el = video;
		if (el && Number.isFinite(el.duration)) duration = el.duration + baseOffset;
	}

	function onTimeUpdate(): void {
		const el = video;
		if (!el) return;
		/*
		 * `scrubbing` may only survive while a pointer is actually down on
		 * the seek row. Slider echoes the controlled value prop through
		 * `onValueChange` when it re-snaps it to the step grid, and an echo
		 * that latched `scrubbing` used to freeze the readout for the whole
		 * session; a stale latch heals here instead.
		 */
		if (scrubbing && !seekEngaged) scrubbing = false;
		if (scrubbing) return;
		confirmFrameProof();
		currentTime = el.currentTime + baseOffset;
		if (el.buffered.length > 0) {
			bufferedStart = el.buffered.start(0) + baseOffset;
			bufferedEnd = el.buffered.end(el.buffered.length - 1) + baseOffset;
		}
		if (watched) void reporter.update(snapshot());
	}

	function onPause(): void {
		playing = false;
		waiting = false;
		controlsVisible = true;
		if (watched) void reporter.update(snapshot(), { force: true });
	}

	function onPlay(): void {
		playing = true;
		ended = false;
		error = null;
		scheduleHide();
	}

	function onPlaying(): void {
		watched = true;
		waiting = false;
		confirmFrameProof();
	}

	function onWaiting(): void {
		if (playing) waiting = true;
	}

	function onSeeked(): void {
		if (video) currentTime = video.currentTime + baseOffset;
		if (watched) void reporter.update(snapshot(), { force: true });
	}

	function onEnded(): void {
		playing = false;
		ended = true;
		controlsVisible = true;
		void reporter.update({ ...snapshot(), completed: true }, { force: true });
		onFinished?.();
	}

	function onMediaError(): void {
		playing = false;
		waiting = false;
		const code = video?.error?.code;
		// A direct play that fails to decode is the capability claim being
		// wrong; the honest answer is the prepared path, not an error the
		// viewer cannot act on (D-058).
		if (
			mode === 'direct' &&
			(code === MediaError.MEDIA_ERR_DECODE || code === MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED)
		) {
			void fallbackToTranscode();
			return;
		}
		if (
			(code === MediaError.MEDIA_ERR_DECODE || code === MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED) &&
			refuseHevcCopy()
		) {
			return;
		}
		switch (code) {
			case MediaError.MEDIA_ERR_NETWORK:
				error = t('player.error.network');
				break;
			case MediaError.MEDIA_ERR_DECODE:
				error = t('player.error.decode');
				break;
			case MediaError.MEDIA_ERR_SRC_NOT_SUPPORTED:
				error = t('player.error.unsupported');
				break;
			default:
				error = t('player.error.failed');
		}
	}

	function retryPlayback(): void {
		error = null;
		// An HLS session lives in an hls.js/MSE instance, not the element's
		// src: reloading the element would detach it and never re-attach.
		if (mode === 'transcode' && delivery === 'hls') {
			attachHLS();
			transcodeReady = true;
			return;
		}
		video?.load();
		void video?.play().catch(() => undefined);
	}

	/* ---------------------------------------------------------------- */
	/* controls                                                          */
	/* ---------------------------------------------------------------- */

	/*
	 * The chrome fades in place (D-064). It is never unmounted: an unmount
	 * reflows the picture and moves the very rows the pointer has to find, so
	 * the reveal zone would slide out from under the cursor trying to wake it.
	 * Opacity keeps the geometry exact — which is what keeps D-061's no-reflow
	 * premise true — and `pointer-events-none` keeps an invisible row from
	 * swallowing a click meant for the picture.
	 */
	const REVEAL_MARGIN_PX = 8;

	const chromeClass = $derived(
		[
			'transition-opacity duration-200',
			controlsVisible ? 'opacity-100' : 'pointer-events-none opacity-0'
		].join(' ')
	);
	// Stacked on an upright phone, the bars are bands of their own beside the
	// picture, not over it: they stay, and only what sits on the picture fades.
	const bandClass = $derived(stacked ? '' : chromeClass);
	// Every button of the deck: one touch-sized box, the shadow that keeps it on a bright frame.
	const DECK = 'size-11 text-foreground drop-shadow-[0_1px_2px_rgba(0,0,0,0.8)]';
	// A wait or a failure owns the picture: the shade over the whole player, and the
	// room for its words between the top bar and the deck (bottom: the deck's height).
	const blocked = $derived((preparingTranscode && !playingFastLane) || !!transcodeError || !!error);
	const NOTE_SHADE = 'absolute inset-0 z-10 bg-background/85';
	const noteRoom = $derived(
		['absolute inset-x-0 top-0 flex flex-col overflow-y-auto overscroll-contain px-6 pb-4 text-center', stacked ? 'pt-12' : 'pt-16'].join(' ')
	);

	// The pointer wakes the chrome only where the chrome lives: when approaching
	// close enough to touch the controls container
	function pointerNearChrome(event: PointerEvent): boolean {
		for (const el of [headerEl, chromeTailEl, chromeFootEl]) {
			if (!el) continue;
			const box = el.getBoundingClientRect();
			if (
				event.clientX >= box.left - REVEAL_MARGIN_PX &&
				event.clientX <= box.right + REVEAL_MARGIN_PX &&
				event.clientY >= box.top - REVEAL_MARGIN_PX &&
				event.clientY <= box.bottom + REVEAL_MARGIN_PX
			) {
				return true;
			}
		}
		return false;
	}

	function onStagePointerMove(event: PointerEvent): void {
		if (pointerNearChrome(event)) {
			revealControls();
		} else if (controlsVisible && !chromePinned()) {
			scheduleHide();
		}
	}

	// Keyboard focus lands on chrome that is only faded, so focus has to reveal
	// it and hold it there: the seek bar stays reachable without a pointer, and
	// a fade must not pull the button out from under a keyboard user (D-061).
	// Only keyboard focus counts: a mouse click leaves focus on the button it
	// hit, and pinning on that would mean the deck never fades again after the
	// first click on it — which is exactly what the fullscreen button did.
	function chromeFocused(): boolean {
		const active = document.activeElement;
		if (!(active instanceof HTMLElement)) return false;
		if (!active.matches(':focus-visible')) return false;
		return headerEl?.contains(active) === true || chromeFootEl?.contains(active) === true;
	}

	// States the chrome must not fade out of: a wait that owns an overlay, a
	// failure the viewer has to act on, a resume banner, a drag in progress, or
	// focus inside the chrome itself.
	function chromePinned(): boolean {
		return settingsOpen || scrubbing || !!error || (preparingTranscode && !playingFastLane) || showResume || chromeFocused();
	}

	function scheduleHide(): void {
		if (hideTimer) clearTimeout(hideTimer);
		if (!playing || chromePinned()) {
			controlsVisible = true;
			return;
		}
		hideTimer = setTimeout(() => {
			hideTimer = null;
			if (playing && !chromePinned()) controlsVisible = false;
		}, HIDE_DELAY_MS);
	}

	function revealControls(): void {
		controlsVisible = true;
		scheduleHide();
	}

	// Escape puts the chrome away without leaving the episode (D-066). Focus
	// inside the chrome still pins it: hiding it would take the focused control
	// off screen with the keyboard still on it.
	function hideChrome(): void {
		if (hideTimer) clearTimeout(hideTimer);
		hideTimer = null;
		if (chromePinned()) return;
		controlsVisible = false;
	}

	/*
	 * A pin that clears has to hand the chrome back to the idle timer. The
	 * resume banner owns its own clock and can outlast `onPlay`, and a scrub
	 * can end without another pointer event: without this effect the early
	 * return above arms nothing and the chrome stays on screen for the rest of
	 * the episode, which is the very report this slice came from. Reading the
	 * pin's inputs here is what makes the release reactive; `controlsVisible`
	 * is only written, so the effect cannot re-trigger itself.
	 */
	$effect(() => {
		if (!playing) return;
		if (chromePinned()) {
			if (hideTimer) clearTimeout(hideTimer);
			hideTimer = null;
			controlsVisible = true;
			return;
		}
		scheduleHide();
	});

	function togglePlay(): void {
		const el = video;
		if (!el) return;
		if (el.paused || el.ended) {
			ended = false;
			void el.play().catch((err: unknown) => {
				// A pause before playback could start (K twice while a seek
				// is still loading) rejects this play with AbortError: that is
				// the viewer's own pause, not the browser refusing to play.
				if (err instanceof DOMException && err.name === 'AbortError') return;
				error = t('player.error.blocked');
			});
		} else {
			el.pause();
		}
	}

	/*
	 * A seek inside what the session has already produced is a plain element
	 * seek: hls.js holds the segment and playback continues without a
	 * hiccup. Past that, waiting for the encoder to reach the target would
	 * take as long as watching it, so the session is rebuilt at the target
	 * instead — the contract's start_sec, the same machinery a resume and a
	 * track change already use.
	 */
	const SEEK_PRODUCED_GRACE_SEC = 3;

	/*
	 * A session only holds the range it was started for: it begins at
	 * baseOffset and has produced as far as its playlist reaches. A target
	 * outside that range has nothing to fetch, so it needs a new session
	 * rather than an element seek the browser would clamp.
	 *
	 * hls.js owns the parsed playlist, so the produced edge is read from it
	 * on demand instead of mirrored in component state: no subscription to
	 * keep in sync, and a destroyed instance simply reports nothing.
	 */
	function producedEdge(): number {
		const edge = hls?.latestLevelDetails?.edge;
		return edge === undefined ? 0 : edge + baseOffset;
	}

	function needsRebuild(target: number): boolean {
		if (mode !== 'transcode' || delivery !== 'hls' || sourceDuration <= 0) return false;
		if (target < baseOffset - SEEK_PRODUCED_GRACE_SEC) return true;
		const produced = producedEdge();
		return produced > 0 && target > produced + SEEK_PRODUCED_GRACE_SEC;
	}

	function seekBy(seconds: number): void {
		seekTo(currentTime + seconds, false);
	}

	/*
	 * Touch and double-click on the picture. A double tap on the left or
	 * right third seeks 10 s back or forward and keeps counting while the
	 * taps continue; it never brings the controls up, so the picture stays
	 * clear while skipping. One tap shows or hides the controls. With a
	 * mouse, a double click seeks the same way and, in the middle, toggles
	 * fullscreen.
	 */
	const TAP_GAP_MS = 280;
	// How far one skip goes (the double tap, the buttons, the arrow keys):
	// the viewer's choice, or by the title's length when left to the
	// player. Ten seconds is a step in an episode and nothing in a two
	// hour film.
	// Kept on the keys Settings > Playback edits too (player-prefs).
	let skipChoice = $state(loadSkip());
	const autoSkip = $derived.by(() => (totalDuration >= 3600 ? 30 : 10));
	const skipSec = $derived.by(() => (skipChoice > 0 ? skipChoice : autoSkip));
	function setSkip(next: number): void {
		skipChoice = next;
		saveSkip(next);
	}
	let lastTap = { at: 0, side: 0 };
	let tapTimer: ReturnType<typeof setTimeout> | null = null;
	let skipFlash = $state<{ side: -1 | 1; total: number; key: number } | null>(null);
	let skipFlashTimer: ReturnType<typeof setTimeout> | null = null;

	function sideOf(event: MouseEvent): -1 | 0 | 1 {
		const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
		const x = (event.clientX - box.left) / box.width;
		return x < 0.36 ? -1 : x > 0.64 ? 1 : 0;
	}

	function skip(side: -1 | 1): void {
		seekBy(side * skipSec);
		const total = skipFlash && skipFlash.side === side ? skipFlash.total + skipSec : skipSec;
		skipFlash = { side, total, key: Date.now() };
		announce(t(side < 0 ? 'player.osd.back' : 'player.osd.forward', { seconds: total }));
		if (skipFlashTimer) clearTimeout(skipFlashTimer);
		skipFlashTimer = setTimeout(() => (skipFlash = null), 700);
	}

	function onSurfacePointerDown(event: PointerEvent): void {
		if (event.pointerType === 'mouse') return; // the stage handles the mouse
		// A touch on the picture must not bring the controls up by itself.
		event.stopPropagation();
		if (settingsOpen) settingsOpen = false;
	}

	function onSurfacePointerUp(event: PointerEvent): void {
		if (event.pointerType === 'mouse') return;
		const side = sideOf(event);
		const now = performance.now();
		const again = now - lastTap.at < TAP_GAP_MS && lastTap.side === side;
		lastTap = { at: now, side };
		if (tapTimer) clearTimeout(tapTimer);
		tapTimer = null;
		if (side !== 0 && (again || skipFlash?.side === side)) {
			skip(side);
			return;
		}
		if (side === 0 && again) {
			togglePlay();
			return;
		}
		tapTimer = setTimeout(() => {
			tapTimer = null;
			if (controlsVisible) hideChrome();
			else revealControls();
		}, TAP_GAP_MS);
	}

	function onSurfaceDoubleClick(event: MouseEvent): void {
		// A double tap also arrives as a double click; the taps were counted.
		if (performance.now() - lastTap.at < 800) return;
		const side = sideOf(event);
		if (side === 0) void toggleFullscreen();
		else skip(side);
	}

	/*
	 * A frame of where the seek bar points, while dragging it or hovering
	 * it. Frames are asked for on a coarse grid (about 150 a title) so a
	 * drag fetches a handful, and the last one that loaded stays up while
	 * the next arrives.
	 */
	let hoverAt = $state<number | null>(null);
	let seekRow = $state<HTMLElement | null>(null);
	let previewSrc = $state('');
	// The storyboard, once it is here: every preview is a tile of one
	// picture, so nothing is fetched while dragging. Until then (and for an
	// item that has none) the single-frame requests below stand in.
	let board = $state<{ layout: StoryboardLayout; url: string } | null>(null);
	$effect(() => {
		const id = item.id;
		board = null;
		let live = true;
		void api.storyboard
			.layout(id)
			.then((layout) => {
				const url = api.storyboard.imageUrl(id, session.token);
				const img = new Image();
				img.onload = () => {
					if (live) board = { layout, url };
				};
				img.src = url;
			})
			.catch(() => undefined);
		return () => {
			live = false;
		};
	});
	const boardStyle = $derived.by(() => {
		if (!board || previewAt === null) return '';
		const { layout, url } = board;
		const i = Math.min(layout.count - 1, Math.max(0, Math.floor(previewAt / layout.interval_sec)));
		const x = (i % layout.columns) / Math.max(1, layout.columns - 1);
		const y = Math.floor(i / layout.columns) / Math.max(1, layout.rows - 1);
		return `background-image:url("${url}");background-size:${layout.columns * 100}% ${layout.rows * 100}%;background-position:${x * 100}% ${layout.rows > 1 ? y * 100 : 0}%`;
	});
	const previewAt = $derived(scrubbing ? scrubValue : hoverAt);
	const previewStep = $derived(Math.max(2, Math.round(totalDuration / 150)));
	const previewWanted = $derived.by(() => {
		if (board || previewAt === null || totalDuration <= 0) return '';
		const at = Math.min(Math.max(0, totalDuration - 1), Math.round(previewAt / previewStep) * previewStep);
		return api.thumbnail.url(item.id, session.token, { at, width: 320 });
	});
	$effect(() => {
		const url = previewWanted;
		if (!url) return;
		const img = new Image();
		img.onload = () => {
			if (previewWanted === url) previewSrc = url;
		};
		img.src = url;
	});
	const previewLeft = $derived.by(() =>
		previewAt === null || seekMax <= 0 ? 0 : Math.min(100, Math.max(0, (previewAt / seekMax) * 100))
	);
	function onSeekHover(event: PointerEvent): void {
		if (event.pointerType !== 'mouse' || !seekRow || seekMax <= 0) return;
		const bar = seekRow.querySelector<HTMLElement>('[data-player-seek]');
		if (!bar) return;
		const box = bar.getBoundingClientRect();
		hoverAt = Math.min(seekMax, Math.max(0, ((event.clientX - box.left) / box.width) * seekMax));
	}

	function seekTo(seconds: number, reveal = false): void {
		const el = video;
		if (!el) return;
		// The authoritative ceiling is the media's own length; the element's
		// duration is the fallback when the server could not probe.
		const ceiling = totalDuration > 0 ? totalDuration : el.duration + baseOffset;
		const target = Math.max(0, Math.min(Number.isFinite(ceiling) ? ceiling : seconds, seconds));
		if (reveal) revealControls();
		if (needsRebuild(target)) {
			seekTarget = target;
			void rebuildAt(target);
			return;
		}
		el.currentTime = Math.max(0, target - baseOffset);
		currentTime = target;
	}

	function setVolume(next: number): void {
		volume = Math.max(0, Math.min(1, next));
		if (video) {
			video.volume = volume;
			video.muted = false;
		}
		muted = false;
		prefs.set('player.volume', String(volume));
		prefs.set('player.muted', 'false');
	}

	function toggleMute(): void {
		muted = !muted;
		if (video) video.muted = muted;
		prefs.set('player.muted', String(muted));
	}

	function setRate(next: number): void {
		rate = next;
		if (video) video.playbackRate = next;
		prefs.set('player.rate', String(next));
	}

	/*
	 * What a key changed, said on the picture for a moment: a key has no
	 * button to light up, and the settings panel is closed. Inside the
	 * player, so it shows in fullscreen too.
	 */
	let osd = $state<string | null>(null);
	let osdTimer: ReturnType<typeof setTimeout> | null = null;
	function showOsd(text: string): void {
		osd = text;
		announce(text);
		if (osdTimer) clearTimeout(osdTimer);
		osdTimer = setTimeout(() => (osd = null), 1200);
	}

	/*
	 * What a screen reader is told: one live region that stays in the page
	 * while only its text changes. A status element created together with its
	 * text, once per key press, may never be announced. The same message twice
	 * in a row (subtitles off, then off again) differs by a no-break space,
	 * so the second press is still a change to announce.
	 */
	let announcement = $state('');
	function announce(text: string): void {
		announcement = announcement === text ? `${text}\u00a0` : text;
	}

	function stepRate(direction: 1 | -1): void {
		const at = RATES.indexOf(rate);
		const next = RATES[Math.min(RATES.length - 1, Math.max(0, (at < 0 ? RATES.indexOf(1) : at) + direction))];
		setRate(next);
		showOsd(next === 1 ? t('player.osd.speedNormal') : t('player.osd.speed', { rate: `${next}×` }));
	}

	// C turns subtitles off, and on again with the track that was on (or the first there is).
	let subtitleBefore = '';
	function toggleSubtitles(): void {
		const choices = [...subtitleTracks.map((track) => String(track.index)), ...sidecars.map((file) => sidecarValue(file.index))];
		if (choices.length === 0) return showOsd(t('player.osd.noSubtitles'));
		if (selectedSubtitle !== '') subtitleBefore = selectedSubtitle;
		selectedSubtitle = toggledSubtitle(selectedSubtitle, subtitleBefore, choices);
		onSubtitleChoice();
		if (selectedSubtitle === '') return showOsd(t('player.osd.subtitlesOff'));
		const file = sidecars.find((f) => sidecarValue(f.index) === selectedSubtitle);
		const track = subtitleTracks.find((tr) => String(tr.index) === selectedSubtitle);
		const name = file ? sidecarLabel(file) : track?.language || track?.title || selectedSubtitle;
		showOsd(t('player.osd.subtitlesOn', { name }));
	}

	/*
	 * Fullscreen is a request, not a guarantee: a browser can refuse it (a
	 * permission policy, a container that forbids it) or not offer the API at
	 * all. A refusal is reported in the player instead of swallowed (D-011),
	 * and playback continues windowed.
	 */
	async function toggleFullscreen(): Promise<void> {
		const el = container;
		if (!el) return;
		const request = el.requestFullscreen?.bind(el);
		try {
			if (document.fullscreenElement) {
				await document.exitFullscreen();
			} else if (request) {
				await request();
			} else {
				fullscreenNotice = t('player.fullscreenUnavailable');
				return;
			}
			fullscreenNotice = null;
		} catch {
			fullscreenNotice = t('player.fullscreenUnavailable');
		}
	}

	function onFullscreenChange(): void {
		fullscreen = document.fullscreenElement !== null;
	}

	/*
	 * How the picture is held (see `orientation.ts`): the screen's way in
	 * full screen, kept for every video, and the quarter turns a clip filmed
	 * on its side is shown with, kept for that file. A browser turns its
	 * screen only in full screen and only where it can; a refusal (a
	 * desktop, a browser without the API) changes nothing.
	 */
	let orient = $state<Orientation>(orientationOf(prefs.get('player.orientation')));
	let turn = $state<Turn>(0);
	let videoWidth = $state(0);
	let videoHeight = $state(0);
	const shown = $derived(shownAspect(videoWidth, videoHeight, turn));
	$effect(() => {
		turn = turnOf(prefs.get(`player.turn.${item.id}`));
	});
	function setOrient(next: Orientation): void {
		orient = next;
		prefs.set('player.orientation', next);
	}
	function setTurn(next: Turn): void {
		turn = next;
		prefs.set(`player.turn.${item.id}`, String(next));
	}
	function onVideoResize(): void {
		videoWidth = video?.videoWidth ?? 0;
		videoHeight = video?.videoHeight ?? 0;
	}
	type Lockable = ScreenOrientation & { lock?: (o: string) => Promise<void> };
	$effect(() => {
		const screenWay = (typeof screen !== 'undefined' ? screen.orientation : undefined) as Lockable | undefined;
		if (!screenWay) return;
		const want = fullscreen ? lockFor(orient, shown) : null;
		if (want && screenWay.lock) void screenWay.lock(want).catch(() => undefined);
		else if (fullscreen) screenWay.unlock?.();
	});

	onMount(() => {
		document.addEventListener('fullscreenchange', onFullscreenChange);
		return () => document.removeEventListener('fullscreenchange', onFullscreenChange);
	});

	// A live elapsed clock, but only while the preparation overlay is up.
	$effect(() => {
		if (!preparingTranscode) return;
		nowMs = Date.now();
		const timer = setInterval(() => (nowMs = Date.now()), 1000);
		return () => clearInterval(timer);
	});

	function skipResumeToStart(): void {
		if (video) video.currentTime = 0;
		showResume = false;
		if (resumeTimer) clearTimeout(resumeTimer);
		resumedFrom = 0;
	}

	/* ---------------------------------------------------------------- */
	/* keyboard                                                          */
	/* ---------------------------------------------------------------- */

	/*
	 * Which keys still belong to the player when a control has focus (D-066).
	 * A focused button or link keeps the two keys that activate it — Space and
	 * Enter — because that is what those keys mean on a control, and a viewer
	 * who clicks fullscreen must not lose the keyboard afterwards. The seek bar
	 * is the one slider the player owns, so its arrows seek by five seconds
	 * instead of nudging a tenth-of-a-second step grid; every other slider
	 * keeps its own keys. Text entry and dropdowns keep everything.
	 */
	function shortcutsAllowed(event: KeyboardEvent): boolean {
		if (event.metaKey || event.ctrlKey || event.altKey) return false;
		const target = event.target;
		if (isTypingTarget(target)) return false;
		if (target instanceof HTMLElement) {
			const tag = target.tagName;
			const activationKey = event.key === ' ' || event.key === 'Enter';
			if ((tag === 'BUTTON' || tag === 'A') && activationKey) return false;
			const slider = target.getAttribute('role') === 'slider';
			if (slider && !target.closest('[data-player-seek]')) return false;
		}
		return true;
	}

	/*
	 * The player listens on the capture phase, so a key it owns is claimed
	 * before the control under the focus acts on it: the slider moves its own
	 * value on an arrow key without asking whether the event was already
	 * handled, and the player's five-second seek would land on top of that
	 * step.
	 */
	function consume(event: KeyboardEvent): void {
		event.preventDefault();
		event.stopPropagation();
	}

	/*
	 * Escape dismisses what the player is showing — the settings panel, then a
	 * fullscreen notice, then the chrome — and never leaves the episode: Back is
	 * the way out, and a viewer reaching for Escape must not lose playback.
	 */
	function onEscape(event: KeyboardEvent): void {
		if (episodes?.overlay && episodes.shown) {
			consume(event);
			episodes.toggle();
			return;
		}
		if (settingsOpen) {
			consume(event);
			settingsOpen = false;
			settingsButton?.focus();
			return;
		}
		if (fullscreenNotice) {
			consume(event);
			fullscreenNotice = null;
			return;
		}
		if (!controlsVisible || !shortcutsAllowed(event)) return;
		consume(event);
		hideChrome();
	}

	function onKeydown(event: KeyboardEvent): void {
		// A dialog over the player (its key list) owns the keyboard: Escape
		// closes it, and no key reaches the video behind it.
		if (keysOpen || document.querySelector('[role="dialog"]')) return;
		if (event.key === 'Escape') {
			onEscape(event);
			return;
		}
		if (!shortcutsAllowed(event)) return;
		switch (event.key) {
			case ' ':
			case 'k':
			case 'K':
				consume(event);
				togglePlay();
				break;
			case 'ArrowLeft':
				consume(event);
				seekBy(-5);
				break;
			case 'ArrowRight':
				consume(event);
				seekBy(5);
				break;
			case 'j':
			case 'J':
				seekBy(-skipSec);
				break;
			case 'l':
			case 'L':
				seekBy(skipSec);
				break;
			case 'ArrowUp':
				consume(event);
				setVolume(volume + 0.05);
				break;
			case 'ArrowDown':
				consume(event);
				setVolume(volume - 0.05);
				break;
			case 'm':
			case 'M':
				toggleMute();
				break;
			case 'f':
			case 'F':
				void toggleFullscreen();
				break;
			case 'r':
			case 'R':
				// A quarter turn clockwise, kept for this file.
				consume(event);
				setTurn(nextTurn(turn));
				break;
			case 'c':
			case 'C':
				consume(event);
				toggleSubtitles();
				break;
			case '<':
			case '>':
				consume(event);
				stepRate(event.key === '>' ? 1 : -1);
				break;
			case 'e':
			case 'E':
				// Not on an upright phone, where the list is under the picture (no `episodes` there).
				if (!episodes) break;
				consume(event);
				episodes.toggle();
				break;
			case 'N':
				// Shift+N, as most web players have it: a bare N is too easy to hit by mistake.
				if (!next) break;
				consume(event);
				next.go();
				break;
			case '?':
				consume(event);
				keysOpen = true;
				break;
		}
	}

	const VolumeIcon = $derived(muted || volume === 0 ? VolumeX : volume < 0.5 ? Volume1 : Volume2);
	// A zero max collapses the slider's step grid to a single step, so every
	// playback position would be snapped away and echoed back as a change.
	// The bar spans the media, not what the encoder has reached so far.
	const seekMax = $derived(totalDuration > 0 ? totalDuration : 1);
	const bufferedLeft = $derived(
		seekMax > 0 ? Math.min(100, Math.max(0, (bufferedStart / seekMax) * 100)) : 0
	);
	const bufferedWidth = $derived(
		seekMax > 0
			? Math.max(0, Math.min(100 - bufferedLeft, ((bufferedEnd - bufferedStart) / seekMax) * 100))
			: 0
	);
	// Preparation is the one wait with no media element reporting for it, so
	// the overlay counts from the server's own start time and shows the
	// fraction when the server has one (D-038/D-039).
	const prepareElapsed = $derived(elapsedSince(prepareStartedAt, nowMs));
	const preparePercent = $derived(Math.round(prepareProgress * 100));

	// Optional playback information uses the actual post-fallback session.
	const telemetry = $derived(
		mode === 'transcode'
			? [
					delivery === 'hls' ? 'HLS' : delivery === 'progressive' ? 'MP4' : t('player.settings.session'),
					selectedQuality || t('player.qualityAuto')
				].join(' · ')
			: t('player.settings.direct')
	);
	// Technical details stay available without competing with the picture.
	const sessionNote = $derived(
		[
			mode === 'transcode' && transcodeReasons.length > 0
				? t('player.settings.transcoding', { reasons: transcodeReasons.join(' · ') })
				: '',
			mode === 'transcode' && delivery
				? delivery === 'hls'
					? t('player.settings.hlsDelivery')
					: t('player.settings.progressiveDelivery')
				: ''
		]
			.filter(Boolean)
			.join('  ·  ')
	);
	// Effect presets by name; the list itself (ids, order) is shared with Settings.
	const EFFECT_LABEL_KEYS = {
		off: 'player.effect.off',
		'anime4k-a': 'player.effect.anime4kA',
		'anime4k-aa': 'player.effect.anime4kAA',
		'anime4k-lite': 'player.effect.anime4kLite',
		'anime4k-dog-x2': 'player.effect.anime4kDogX2'
	} as const satisfies Record<EffectPreset, string>;
	const effectLabel = (id: EffectPreset): string => t(EFFECT_LABEL_KEYS[id]);
</script>

<svelte:window
	onkeydowncapture={onKeydown}
	onpointerdown={(event) => {
		// Stacked, the open panel lies over the list under the player: a tap
		// there closes it, as a tap on the picture does (the stage's own
		// handler), and only closes it: the episode under the finger stays.
		if (stacked && settingsOpen && event.target instanceof Node && !container?.contains(event.target)) {
			settingsOpen = false;
			dismissedAt = performance.now();
		}
	}}
	onclickcapture={(event) => {
		if (dismissedAt === 0) return;
		if (performance.now() - dismissedAt < 700) {
			event.preventDefault();
			event.stopPropagation();
		}
		dismissedAt = 0;
	}}
	onpointerup={() => (seekEngaged = false)}
	onpointercancel={() => (seekEngaged = false)}
/>

<div
	bind:this={container}
	bind:clientHeight={stageHeight}
	class={[
		// Open over the list under a stacked player, the settings panel may not be clipped.
		'relative flex w-full flex-col justify-end bg-black',
		stacked && settingsOpen ? 'overflow-visible' : 'overflow-hidden',
		stacked ? 'h-auto' : 'h-full',
		// Upright, the wait's words are taller than the 16:9 band: the player grows for them.
		stacked && preparingTranscode ? 'min-h-[30rem]' : '',
		controlsVisible ? '' : 'cursor-none',
		subtitleBgClass,
		subtitleSizeClass
	].join(' ')}
	style:--cue-lift={`${cueLift}px`}
	role="region"
	aria-label={t('player.region', { title })}
	onpointermove={onStagePointerMove}
	onpointerdown={(event) => {
		if (settingsOpen && event.target instanceof Node && !chromeTailEl?.contains(event.target) && !settingsButton?.contains(event.target)) settingsOpen = false;
		revealControls();
	}}
	onfocusin={revealControls}
>
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div
		class="absolute inset-0 z-10 touch-manipulation select-none"
		onpointerdown={onSurfacePointerDown}
		onpointerup={onSurfacePointerUp}
		ondblclick={onSurfaceDoubleClick}
	></div>
	{#if skipFlash}
		{#key skipFlash.key}
			<div
				class={[
					'skip-flash pointer-events-none absolute inset-y-0 z-10 flex w-[36%] items-center justify-center',
					skipFlash.side < 0 ? 'left-0 rounded-r-[50%]' : 'right-0 rounded-l-[50%]'
				].join(' ')}
				aria-hidden="true"
			>
				<span class="rounded-full bg-black/55 px-3.5 py-1.5 text-sm font-semibold tabular-nums text-white backdrop-blur">
					{skipFlash.side < 0 ? '−' : '+'}{skipFlash.total}s
				</span>
			</div>
		{/key}
	{/if}
	<!-- Seen: the message on the picture. Heard: the live region below, which stays mounted. -->
	{#if osd}
		<div class="pointer-events-none absolute inset-x-0 top-20 z-20 flex justify-center" aria-hidden="true">
			<span class="rounded-full bg-black/65 px-4 py-1.5 text-sm font-semibold text-white backdrop-blur">{osd}</span>
		</div>
	{/if}
	<p class="sr-only" role="status" aria-live="polite" aria-atomic="true">{announcement}</p>
	<header
		bind:this={headerEl}
		class={[
			'absolute inset-x-0 top-0 z-20 flex items-center gap-4 bg-transparent bg-gradient-to-b from-black/60 to-transparent px-4 sm:px-6',
			stacked ? 'h-12' : 'h-16',
			bandClass
		].join(' ')}
	>
		<button
			type="button"
			class="inline-flex min-h-11 shrink-0 items-center gap-2 rounded-md px-2 text-sm text-foreground drop-shadow-[0_1px_2px_rgba(0,0,0,0.8)] transition-colors hover:bg-surface-hover/60"
			onclick={() => leavePlayback(`/item/${item.id}`)}
		>
			<ArrowLeft class="size-5" aria-hidden="true" /> {t('player.back')}
		</button>
		<p
			class="min-w-0 truncate text-base font-medium text-foreground drop-shadow-[0_1px_2px_rgba(0,0,0,0.8)] sm:text-lg"
		>
			{title}
		</p>
	</header>

	<!-- Stacked, the picture is a band of its own under the top bar (h-12), in the
	     picture's shape (a tall clip a tall band, up to most of the screen). The
	     stage is a size container: a quarter-turned picture is laid out in it swapped. -->
	<div
		class={['letterbox bg-black [container-type:size]', stacked ? 'relative mt-12 max-h-[65dvh] w-full shrink-0' : 'absolute inset-0'].join(' ')}
		style:aspect-ratio={stacked ? String(bandAspect(shown)) : undefined}
	>
		<div class="absolute inset-0" style={turnStyle(turn)}>
		<video
			bind:this={video}
			src={streamSrc}
			class={[
				'absolute inset-0 size-full object-contain transition-opacity duration-100',
				rendererActive ? 'opacity-0' : 'opacity-100'
			].join(' ')}
			preload="metadata"
			playsinline
			onloadedmetadata={onLoadedMetadata}
			ondurationchange={onDurationChange}
			ontimeupdate={onTimeUpdate}
			onpause={onPause}
			onplay={onPlay}
			onplaying={onPlaying}
			onwaiting={onWaiting}
			onseeked={onSeeked}
			onended={onEnded}
			onerror={onMediaError}
			onresize={onVideoResize}
		>
			<!-- No captions are transcribed yet; the element keeps native
			     accessibility semantics without inventing fake tracks. The key
			     block rebuilds the element when the sidecar changes, which is
			     what makes switching tracks during direct play reliable. -->
			{#if subtitleSrc}
				{#key subtitleSrc}
					<track
						bind:this={trackEl}
						kind="subtitles"
						srclang={selectedSubtitleLanguage}
						label={t('player.subtitlesTrack')}
						src={subtitleSrc}
						default
						onerror={() => (trackFailed = true)}
					/>
				{/key}
			{/if}
			<track kind="captions" />
		</video>
		<canvas
			bind:this={webgpuCanvas}
			class={[
				'pointer-events-none absolute inset-0 size-full object-contain transition-opacity duration-100',
				rendererActive && rendererBackend === 'WebGPU' ? 'opacity-100' : 'opacity-0'
			].join(' ')}
			aria-hidden="true"
		></canvas>
		<canvas
			bind:this={webglCanvas}
			class={[
				'pointer-events-none absolute inset-0 size-full object-contain transition-opacity duration-100',
				rendererActive && rendererBackend === 'WebGL2' ? 'opacity-100' : 'opacity-0'
			].join(' ')}
			aria-hidden="true"
		></canvas>
		{#if drawCues && cueTrack}
			<CueOverlay track={cueTrack} video={video} size={subtitleSize} lift={cueLift} />
		{/if}
		</div>

	<!-- Buffering -->
	{#if waiting && !error && (!preparingTranscode || playingFastLane)}
		<div class="pointer-events-none absolute inset-0 flex items-center justify-center">
			<Spinner class="size-10 text-muted" label={t('player.buffering')} />
		</div>
	{/if}

	<!-- One play button for each kind of pointer. On a touch screen: play and
	     the two skips in the middle of the picture, with the chrome, as phone
	     players do; the bar drops its own. With a mouse: the bar's button, and
	     a click on the paused picture plays it (D-064 lets a click never pause). -->
	{#if transcodeReady && !error && !settingsOpen && !keysOpen}
		{#if coarse}
			<div class={['absolute inset-0 z-10 flex items-center justify-center gap-10', chromeClass, 'pointer-events-none'].join(' ')}>
				<button type="button" class={['flex size-12 items-center justify-center rounded-full bg-black/45 text-white backdrop-blur', controlsVisible ? 'pointer-events-auto' : ''].join(' ')} aria-label={t('player.backSeconds', { seconds: skipSec })} onclick={() => seekBy(-skipSec)}>
					<span class="relative flex items-center justify-center"><SkipBack class="size-7" aria-hidden="true" /><span class="absolute text-[9px] font-semibold leading-none tracking-tight tabular-nums">{skipSec}</span></span>
				</button>
				{#if waiting && !ended}
					<!-- The buffering spinner takes the middle meanwhile. -->
					<span class="size-16" aria-hidden="true"></span>
				{:else}
					<button type="button" class={['flex size-16 items-center justify-center rounded-full border border-white/40 bg-black/65 text-white shadow-[0_8px_30px_rgba(0,0,0,0.5)] backdrop-blur', controlsVisible ? 'pointer-events-auto' : ''].join(' ')} aria-label={ended ? t('player.playAgain') : playing ? t('player.pause') : t('player.play')} onclick={togglePlay}>
						{#if ended}<RotateCcw class="size-7" aria-hidden="true" />{:else if playing}<Pause class="size-7 fill-current" aria-hidden="true" />{:else}<Play class="size-7 translate-x-0.5 fill-current" aria-hidden="true" />{/if}
					</button>
				{/if}
				<button type="button" class={['flex size-12 items-center justify-center rounded-full bg-black/45 text-white backdrop-blur', controlsVisible ? 'pointer-events-auto' : ''].join(' ')} aria-label={t('player.forwardSeconds', { seconds: skipSec })} onclick={() => seekBy(skipSec)}>
					<span class="relative flex items-center justify-center"><SkipForward class="size-7" aria-hidden="true" /><span class="absolute text-[9px] font-semibold leading-none tracking-tight tabular-nums">{skipSec}</span></span>
				</button>
			</div>
		{:else if ended || (!playing && !waiting)}
			<!-- Not a second button: the bar's is the one to see and to reach with Tab. -->
			<button type="button" class="absolute inset-0 z-10 cursor-pointer" tabindex="-1" aria-hidden="true" onclick={togglePlay}></button>
		{/if}
	{/if}

	<!-- A refused fullscreen request is a failure the viewer asked for: it is
	     reported where they are looking, and playback keeps going windowed. -->
	{#if fullscreenNotice}
		<div
			data-fullscreen-notice
			role="status"
			class="absolute right-4 top-20 z-30 flex max-w-sm items-start gap-2 rounded-md border border-line/40 bg-background/95 px-4 py-2.5 text-sm text-foreground shadow-lg backdrop-blur-xl sm:right-6"
		>
			<span>{fullscreenNotice}</span>
			<IconButton
				label={t('player.dismissNotice')}
				onclick={() => (fullscreenNotice = null)}
			>
				<X class="size-4" />
			</IconButton>
		</div>
	{/if}

	</div>

	<!-- The waits and failures shade the whole player above the touch surface (z-10),
	     so their buttons take the click: in the picture's box they sat under that
	     surface, which took every click and tap meant for Retry. Their words sit in
	     the room between the top bar and the deck, both of which stay usable above
	     the shade (Back, and the settings' Open with while a transcode is prepared):
	     centred on the whole player, the deck covered Back to details on a phone on
	     its side, and on an upright phone the note ran over the seek bar. -->
	{#if preparingTranscode && !playingFastLane}
		<div class={NOTE_SHADE}>
			<div class={noteRoom} style:bottom={`${footHeight}px`}>
				<div class="m-auto flex max-w-md flex-col items-center gap-3">
					<Spinner class="size-10 text-muted" label={t('player.prepare.label')} />
					<div>
						<p class="text-sm text-foreground">
							{seekTarget > 0 ? t('player.prepare.seeking', { time: formatTime(seekTarget) }) : t('player.prepare.first')}
						</p>
						<p class="mt-2 font-mono text-xs uppercase tracking-[0.14em] tabular-nums text-muted">
							{t('player.prepare.elapsed', { time: formatTime(prepareElapsed) })}
						</p>
						{#if prepareProgress > 0}
							<div
								class="mx-auto mt-4 h-[3px] w-56 overflow-hidden bg-line/30"
								role="progressbar"
								aria-label={t('player.prepare.progress')}
								aria-valuemin="0"
								aria-valuemax="100"
								aria-valuenow={preparePercent}
							>
								<div class="h-full bg-accent" style={`width:${preparePercent}%`}></div>
							</div>
							<p class="mt-1.5 font-mono text-[11px] uppercase tracking-[0.14em] text-muted">
								{t('player.prepare.percent', { percent: preparePercent })}
							</p>
						{/if}
						<!-- A phone on its side keeps the wait, the time and the way out: the why is for a taller screen. -->
						{#if seekTarget > 0}
							<p class="mt-4 text-xs leading-relaxed text-muted [@media(max-height:500px)]:hidden">{t('player.prepare.seekHint')}</p>
						{:else}
							<p class="mt-4 text-xs leading-relaxed text-muted [@media(max-height:500px)]:hidden">{t('player.prepare.firstHint')}</p>
						{/if}
						<p class="mt-2 text-xs leading-relaxed text-muted">{t('player.prepare.leaveHint')}</p>
						<button
							class="mt-5 inline-flex items-center gap-1.5 border border-line/40 px-4 py-2 font-mono text-[11px] uppercase tracking-[0.14em] text-foreground hover:bg-surface-hover"
							onclick={() => leavePlayback(`/item/${item.id}`)}
						>
							<ArrowLeft class="size-3.5" aria-hidden="true" /> {t('player.backToDetails')}
						</button>
					</div>
				</div>
			</div>
		</div>
	{:else if transcodeError}
		<div class={NOTE_SHADE} role="alert">
			<div class={noteRoom} style:bottom={`${footHeight}px`}>
				<div class="m-auto max-w-md">
					<TriangleAlert class="mx-auto size-8 text-warning" />
					<p class="mt-3 text-sm text-foreground">{transcodeError}</p>
					<button
						class="mt-5 inline-flex items-center gap-1.5 bg-accent px-4 py-2 font-mono text-[11px] uppercase tracking-[0.14em] text-accent-fg hover:bg-accent-hover"
						onclick={() => void prepareTranscode()}
					>
						<RotateCcw class="size-3.5" aria-hidden="true" /> {t('player.prepare.retry')}
					</button>
				</div>
			</div>
		</div>
	{/if}

	<!-- Error -->
	{#if error}
		<div class={NOTE_SHADE} role="alert">
			<div class={noteRoom} style:bottom={`${footHeight}px`}>
				<div class="m-auto max-w-md">
					<TriangleAlert class="mx-auto size-8 text-warning" />
					<p class="mt-3 text-sm text-foreground">{error}</p>
					<div class="mt-5 flex justify-center gap-2">
						<button
							class="inline-flex items-center gap-1.5 bg-accent px-4 py-2 font-mono text-[11px] uppercase tracking-[0.14em] text-accent-fg hover:bg-accent-hover"
							onclick={retryPlayback}
						>
							<RotateCcw class="size-3.5" aria-hidden="true" /> {t('player.error.retry')}
						</button>
						<a
							href={`/item/${item.id}`}
							onclick={(e) => {
								e.preventDefault();
								leavePlayback(`/item/${item.id}`);
							}}
							class="inline-flex items-center border border-line/40 px-4 py-2 font-mono text-[11px] uppercase tracking-[0.14em] text-foreground hover:bg-surface-hover"
						>
							{t('player.backToDetails')}
						</a>
					</div>
				</div>
			</div>
		</div>
	{/if}


	<!-- Keep settings inside the player so they also work in fullscreen. -->
	{#if settingsOpen}
		<div
			bind:this={chromeTailEl}
			id="player-settings"
			role="region"
			aria-label={t('player.settings.title')}
			class={[
				'player-settings absolute right-3 z-30 w-[min(15.5rem,calc(100%-1.5rem))] overflow-y-auto rounded-lg border border-line/60 bg-background px-3 py-1.5 text-foreground shadow-xl md:w-[min(22rem,calc(100%-1.5rem))] md:p-4 sm:right-6',
				// Upright and stacked, the panel drops from the deck's gear over
				// what comes next: from the top of the player it covered the top
				// bar and the title, and the picture alone is too short for it.
				// Upright in full screen it rises from the deck, short of the top bar.
				stacked
					? 'top-full mt-1'
					: upright
						? 'bottom-24 max-h-[calc(100%-10rem)]'
						: 'bottom-24 max-h-[calc(100%-8rem)] md:bottom-28 md:max-h-[calc(100%-12rem)] [@media(max-height:500px)]:top-3 [@media(max-height:500px)]:bottom-[5.5rem] [@media(max-height:500px)]:max-h-none [@media(max-height:500px)]:py-1.5'
			].join(' ')}
			style:max-height={stacked ? `calc(100dvh - ${stageHeight}px - 0.75rem)` : undefined}
		>
			<!-- A screen this short (a phone on its side) keeps the panel for the
			     settings themselves: the heading and Open with took all of it. -->
			<div class="mb-3 flex items-center justify-between max-md:hidden [@media(max-height:500px)]:hidden">
				<h2 class="text-base font-semibold">{t('player.settings.title')}</h2>
				<IconButton label={t('player.settings.close')} onclick={() => { settingsOpen = false; settingsButton?.focus(); }}><X class="size-5" /></IconButton>
			</div>
			<div class="mb-4 border-b border-line/60 pb-4 max-md:hidden [@media(max-height:500px)]:hidden"><ExternalPlayers itemId={item.id} onOpen={() => video?.pause()} /></div>
			<label class="chrome-chip">
				{t('player.settings.speed')}
				<select class="chrome-select" value={rate} onchange={(event) => setRate(Number(event.currentTarget.value))} aria-label={t('player.settings.speedLabel')}>
					{#each RATES as option (option)}<option value={option}>{option === 1 ? t('player.settings.speedNormal') : t('player.settings.speedRate', { rate: option })}</option>{/each}
				</select>
			</label>
			<label class="chrome-chip">
				{t('player.settings.screen')}
				<select class="chrome-select" value={orient} onchange={(event) => setOrient(orientationOf(event.currentTarget.value))} aria-label={t('player.settings.screenLabel')}>
					{#each ORIENTATIONS as option (option)}<option value={option}>{t(`player.settings.screen_${option}`)}</option>{/each}
				</select>
			</label>
			<label class="chrome-chip">
				{t('player.settings.turn')}
				<select class="chrome-select" value={turn} onchange={(event) => setTurn(turnOf(event.currentTarget.value))} aria-label={t('player.settings.turnLabel')}>
					{#each TURNS as option (option)}<option value={option}>{option === 0 ? t('player.settings.turnNone') : t('player.settings.turnDegrees', { degrees: option })}</option>{/each}
				</select>
			</label>
			<label class="chrome-chip">
				{t('player.settings.skip')}
				<select class="chrome-select" value={skipChoice} onchange={(event) => setSkip(Number(event.currentTarget.value))} aria-label={t('player.settings.skipLabel')}>
					{#each SKIP_CHOICES as option (option)}<option value={option}>{option === 0 ? t('player.settings.skipAuto', { seconds: autoSkip }) : t('player.settings.skipSeconds', { seconds: option })}</option>{/each}
				</select>
			</label>
			<label class="chrome-chip">
				{t('player.settings.effects')}
				<select class="chrome-select" bind:value={selectedEffect} aria-label={t('player.settings.effectsLabel')} onchange={() => { effectManual = true; effectError = null; }}>
					{#each EFFECT_PRESETS as preset (preset.id)}<option value={preset.id}>{effectLabel(preset.id)}</option>{/each}
				</select>
			</label>
			{#if (playbackOptions?.effects?.length ?? 0) > 0}
				<label class="chrome-chip">
					{t('player.settings.renderOn')}
					<select class="chrome-select" bind:value={renderOn} aria-label={t('player.settings.renderOnLabel')} onchange={() => { effectError = null; }}>
						<option value="client">{t('player.settings.renderClient')}</option>
						<option value="server">{t('player.settings.renderServer')}</option>
					</select>
				</label>
			{/if}
			{#if effectError && selectedEffect !== 'off'}<p class="mt-1 text-xs text-danger" role="status">{t('player.settings.effectUnavailable', { reason: effectError })}</p>{/if}
			<a class="mt-1 block text-xs text-accent hover:underline" href="/settings/playback#effects">{t('player.settings.effectDefaults')}</a>
			<!-- Offered in direct play as well: the file's audio and size were
			     fixed there, and a second language or a smaller stream had no
			     way in short of a setting nobody would find. -->
			{#if expectsVideo && qualities.length > 0}
				<label class="chrome-chip">
					{t('player.settings.quality')}
					<select
						class="chrome-select"
						bind:value={selectedQuality}
						onchange={onQualityChoice}
						aria-label={t('player.settings.qualityLabel')}
					>
						<option value="">{t(mode === 'transcode' ? 'player.qualityAuto' : 'player.qualityOriginal')}</option>
						{#each qualities as quality (quality.name)}
							<option value={quality.name}>
								{quality.bitrate_kbps ? t('player.settings.qualityRung', { name: quality.name, mbps: Math.round(quality.bitrate_kbps / 1000) }) : quality.name}
							</option>
						{/each}
					</select>
				</label>
			{/if}
			{#if audioTracks.length > 1}
				<label class="chrome-chip">
					{t('player.settings.audio')}
					<select
						class="chrome-select"
						bind:value={selectedAudio}
						onchange={onAudioChoice}
						aria-label={t('player.settings.audioLabel')}
					>
						<option value="">{t('player.settings.trackDefault')}</option>
						{#each audioTracks as track (track.index)}
							<option value={String(track.index)}>
								{trackName(track, i18n.locale, t('player.settings.trackNumber', { index: track.index }))}
							</option>
						{/each}
					</select>
				</label>
			{/if}
			{#if subtitleTracks.length > 0 || sidecars.length > 0 || hasSubtitle || selectedSubtitle !== ''}
				<label class="chrome-chip">
					{t('player.settings.subtitles')}
					<select
						class="chrome-select"
						bind:value={selectedSubtitle}
						onchange={onSubtitleChoice}
						aria-label={t('player.settings.subtitlesLabel')}
					>
						<option value="">{t('player.settings.subtitlesOff')}</option>
						{#each subtitleTracks as track (track.index)}
							<option value={String(track.index)}>
								{trackName(track, i18n.locale, t('player.settings.trackNumber', { index: track.index }))}
							</option>
						{/each}
						{#each sidecars as file (file.index)}
							<option value={sidecarValue(file.index)}>{sidecarLabel(file)}</option>
						{/each}
					</select>
				</label>
				<label class="chrome-chip">
					{t('player.settings.subtitleStyle')}
					<select
						class="chrome-select"
						value={subtitleBg}
						onchange={(e) => setSubtitleBg(e.currentTarget.value as 'none' | 'box')}
						aria-label={t('player.settings.subtitleStyleLabel')}
					>
						<option value="none">{t('player.settings.styleNone')}</option>
						<option value="box">{t('player.settings.styleBox')}</option>
					</select>
				</label>
				<label class="chrome-chip">
					{t('player.settings.subtitleSize')}
					<select
						class="chrome-select"
						value={subtitleSize}
						onchange={(e) => setSubtitleSize(e.currentTarget.value as 'small' | 'medium' | 'large')}
						aria-label={t('player.settings.subtitleSizeLabel')}
					>
						<option value="small">{t('playerPrefs.sizeSmall')}</option>
						<option value="medium">{t('playerPrefs.sizeMedium')}</option>
						<option value="large">{t('playerPrefs.sizeLarge')}</option>
					</select>
				</label>
			{/if}
			<details class="mt-4 border-t border-line/40 pt-3 text-xs leading-relaxed text-muted">
				<summary class="cursor-pointer py-2 text-sm">{t('player.settings.info')}</summary>
				<p class="mt-2 font-mono">{telemetry}</p>
				{#if browserProfile}<p class="mt-2">{t('player.settings.rendererProfile', { name: browserProfile.id === 'brave' ? 'Brave' : t('player.settings.rendererDefault') })}</p>{/if}
				{#if rendererBackend}<p class="mt-2">{t('player.settings.effectsBackend', { backend: rendererBackend })}</p>{/if}
				{#if subtitleSrc}
					<p class="mt-2">{drawCues ? t('player.settings.subtitlesOverlay') : t('player.settings.subtitlesNative')}</p>
				{:else if embeddedSubtitle !== '' && mode === 'transcode'}
					<p class="mt-2">{t('player.settings.subtitlesBurned')}</p>
				{/if}
				{#if sessionNote}<p class="mt-2">{sessionNote}</p>{/if}
			</details>
		</div>
	{/if}

	<!-- Not under a wait or failure note: "Preparing this video" beside "Request failed" contradicted it. -->
	{#if directFallbackNote && !blocked}
		<p
			class={[
				'relative z-20 bg-transparent px-4 pt-2 text-xs leading-relaxed text-muted drop-shadow-[0_1px_2px_rgba(0,0,0,0.8)]',
				chromeClass
			].join(' ')}
		>
			{t('player.preparingForBrowser')}
		</p>
	{/if}

	<!-- Transport deck: transparent to keep subtitles visible (D-065/D-066). -->
	<footer
		bind:this={chromeFootEl}
		bind:clientHeight={footHeight}
		class={[
			// On the picture the controls are white, not the page's muted grey.
			'relative z-20 px-3 pb-3 sm:px-6 sm:pb-4 [&_button:not(.bg-accent)]:text-white/90 [&_button:not(.bg-accent):hover]:text-white',
			// Stacked, the deck is a band under the picture: no fade to lay over it.
			stacked ? 'pt-2' : 'bg-gradient-to-t from-black/90 via-black/55 to-transparent pt-10',
			bandClass
		].join(' ')}
	>
		<!-- Where playback picked up, in the bar it belongs to. -->
		{#if showResume && resumedFrom > 0}
			<p class="mb-1 flex items-center gap-3 text-xs text-white/85">
				{t('player.resuming', { time: formatTime(resumedFrom) })}
				<button class="rounded-md border border-white/30 px-2 py-0.5 font-medium text-white hover:bg-white/10" onclick={skipResumeToStart}>{t('player.startOver')}</button>
			</p>
		{/if}
		<!-- Seek -->
		<!-- svelte-ignore a11y_no_static_element_interactions -->
		<div
			bind:this={seekRow}
			class="group/seek relative flex items-center gap-3"
			onpointermove={onSeekHover}
			onpointerleave={() => (hoverAt = null)}
		>
			{#if previewAt !== null && totalDuration > 0}
				<div class={['pointer-events-none absolute bottom-full left-0 mb-2', coarse ? 'right-0' : 'right-[6.5rem] sm:right-[7.5rem]'].join(' ')} aria-hidden="true">
					<div class="absolute bottom-0 w-44 -translate-x-1/2 sm:w-56" style={`left: clamp(5.5rem, ${previewLeft}%, calc(100% - 5.5rem))`}>
						<div class="overflow-hidden rounded-lg border border-white/20 bg-black shadow-[0_10px_30px_rgba(0,0,0,0.6)]">
							{#if board}
								<div class="aspect-video w-full bg-no-repeat" style={boardStyle}></div>
							{:else if previewSrc}
								<img src={previewSrc} alt="" class="aspect-video w-full object-contain" />
							{:else}
								<div class="aspect-video w-full bg-black"></div>
							{/if}
						</div>
						<p class="mt-1 text-center text-xs font-semibold tabular-nums text-white drop-shadow-[0_1px_2px_rgba(0,0,0,0.9)]">{formatTime(previewAt)}</p>
					</div>
				</div>
			{/if}
			<Slider.Root
				type="single"
				value={scrubbing ? scrubValue : currentTime}
				max={seekMax}
				step={0.1}
				data-player-seek
				onpointerdown={() => (seekEngaged = true)}
				onValueChange={(v) => {
					/*
					 * bits-ui also emits this callback when it re-snaps the
					 * controlled `value` prop onto the step grid — an echo of
					 * the position we passed in, not a user gesture. Only a
					 * change that departs from playback starts a scrub;
					 * latching it on the echo leaves `onValueCommit` forever
					 * un-called, which used to freeze the readout and keep the
					 * controls on screen.
					 */
					if (!scrubbing && Math.abs(v - currentTime) <= 0.06) return;
					scrubbing = true;
					scrubValue = v;
				}}
				onValueCommit={(v) => {
					seekTo(v, true);
					scrubbing = false;
				}}
				class="relative flex h-6 w-full touch-none select-none items-center"
			>
				<!-- Thick enough to aim at; thicker still under the pointer. -->
				<span class="relative h-1.5 w-full grow overflow-hidden rounded-full bg-white/30 transition-[height] duration-150 hover:h-2">
					<!-- The ready range sits where it actually is: a resumed or
					     re-seeked session begins partway into the episode. -->
					<span
						class="absolute inset-y-0 bg-foreground/25"
						style={`left:${bufferedLeft}%;width:${bufferedWidth}%`}
					></span>
					<Slider.Range class="absolute h-full bg-accent" />
				</span>
				<Slider.Thumb
					index={0}
					aria-label={t('player.seek')}
					class="block size-4 rounded-full bg-accent shadow-[0_0_0_3px_rgba(0,0,0,0.25)] transition-transform duration-150 hover:scale-125 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
				/>
			</Slider.Root>
			{#if !coarse}{@render clock()}{/if}
		</div>

		<!-- Transport: every button one size, one gap, so the row keeps one rhythm
		     (the mute, list and full screen buttons were a size smaller than the rest).
		     On a touch screen play and the skips are on the picture, and the time
		     takes the row's start, across from the buttons. -->
		<div class="mt-1 flex items-center gap-1">
			{#if coarse}
				<span class="ps-1">{@render clock()}</span>
			{:else}
				<!-- One of the bar's buttons, drawn like them: the accent block read as a second kind of play button beside the one on the picture. -->
				<IconButton label={ended ? t('player.playAgain') : playing ? t('player.pause') : t('player.play')} class={DECK} onclick={togglePlay}>
					{#if ended}<RotateCcw class="size-6" />{:else if playing}<Pause class="size-6 fill-current" />{:else}<Play class="size-6 fill-current" />{/if}
				</IconButton>
				<!-- The step inside the arrow's ring: at the bar's 24 px the two digits touched the
				     ring, so the ring is a size up and the digits sit tight inside it. -->
				<IconButton label={t('player.backSeconds', { seconds: skipSec })} class={`relative ${DECK}`} onclick={() => seekBy(-skipSec)}>
					<SkipBack class="size-7" /><span class="absolute text-[9px] font-semibold leading-none tracking-tight tabular-nums">{skipSec}</span>
				</IconButton>
				<IconButton label={t('player.forwardSeconds', { seconds: skipSec })} class={`relative ${DECK}`} onclick={() => seekBy(skipSec)}>
					<SkipForward class="size-7" /><span class="absolute text-[9px] font-semibold leading-none tracking-tight tabular-nums">{skipSec}</span>
				</IconButton>
			{/if}

			<div class={['flex items-center gap-1', coarse ? 'ms-auto' : ''].join(' ')}>
				<!-- On to the next episode from the bar, where every other player keeps it: the list
				     beside the picture is hidden on narrower screens, and the end card waits for the end. -->
				{#if next}
					<IconButton label={t('player.nextEpisodeNamed', { name: next.label })} class={DECK} onclick={() => next?.go()}>
						<NextEpisode class="size-6" />
					</IconButton>
				{/if}
				<IconButton label={muted ? t('player.unmute') : t('player.mute')} class={DECK} onclick={toggleMute}>
					<VolumeIcon class="size-6" />
				</IconButton>
				<!-- A touch screen sets the volume with its own keys. -->
				{#if !coarse}
					<div class="hidden w-20 ps-1 md:block">
						<Slider.Root
							type="single"
							value={muted ? 0 : volume}
							max={1}
							step={0.02}
							onValueChange={setVolume}
							class="relative flex h-6 touch-none select-none items-center"
						>
							<span class="relative h-[3px] w-full grow overflow-hidden bg-line/25">
								<Slider.Range class="absolute h-full bg-foreground" />
							</span>
							<Slider.Thumb
								index={0}
								aria-label={t('player.volume')}
								class="block size-3 rounded-full bg-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
							/>
						</Slider.Root>
					</div>
				{/if}
			</div>

			<div class={['flex items-center gap-1', coarse ? '' : 'ms-auto'].join(' ')}>
				{#if !coarse}
					<IconButton label={t('player.shortcuts')} class={`max-md:hidden ${DECK}`} onclick={() => (keysOpen = true)}>
						<Keyboard class="size-6" />
					</IconButton>
				{/if}
				{#if episodes}
					<!-- The list beside the picture takes a quarter of a laptop's width: it can step aside.
					     Narrower, the same button opens it as a drawer over the picture's edge. -->
					<span class="contents" data-episodes-toggle>
						<IconButton label={episodes.shown ? t('player.episodesHide') : t('player.episodesShow')} class={DECK} onclick={episodes.toggle}>
							{#if episodes.shown}<PanelRightClose class="size-6" />{:else}<PanelRightOpen class="size-6" />{/if}
						</IconButton>
					</span>
				{/if}
				<button bind:this={settingsButton} type="button" aria-label={t('player.settings.title')} aria-expanded={settingsOpen} aria-controls="player-settings" class={`inline-flex items-center justify-center rounded-md hover:bg-surface-hover/60 ${DECK}`} onclick={() => (settingsOpen = !settingsOpen)}>
					<Settings class="size-6" />
					<span class="sr-only">{t('player.settings.title')}</span>
				</button>
				<IconButton
					label={fullscreen ? t('player.exitFullscreen') : t('player.fullscreen')}
					class={DECK}
					onclick={() => void toggleFullscreen()}
				>
					{#if fullscreen}<Minimize class="size-6" />{:else}<Maximize class="size-6" />{/if}
				</IconButton>
			</div>
		</div>
	</footer>
</div>

{#snippet clock()}
	<span class="shrink-0 text-xs tabular-nums text-foreground drop-shadow-[0_1px_2px_rgba(0,0,0,0.8)] sm:text-sm">
		{formatTime(scrubbing ? scrubValue : currentTime)} <span class="text-muted">/ {formatTime(totalDuration)}</span>
	</span>
{/snippet}

<Modal bind:open={keysOpen} title={t('shortcuts.title')}>
	<dl class="mt-2 grid grid-cols-[auto_1fr] items-center gap-x-5 gap-y-2.5 text-sm">
		{#each [[['Space', 'K'], t('player.keys.play')], [['←', '→'], t('player.keys.seek', { seconds: 5 })], [['J', 'L'], t('player.keys.seek', { seconds: skipSec })], [['↑', '↓'], t('player.keys.volume')], [['M'], t('player.keys.mute')], [['C'], t('player.keys.subtitles')], [['<', '>'], t('player.keys.speed')], [['F'], t('player.keys.fullscreen')], [['R'], t('player.keys.turn')], ...(episodes ? [[['E'], t('player.keys.episodes')] as [string[], string]] : []), ...(next ? [[['Shift', 'N'], t('player.nextEpisode')] as [string[], string]] : []), [['Esc'], t('player.keys.escape')], [['?'], t('shortcuts.help')]] as [keys, what] (what)}
			<dt class="flex gap-1">{#each keys as key (key)}<kbd>{key}</kbd>{/each}</dt>
			<dd class="text-muted">{what}</dd>
		{/each}
	</dl>
</Modal>

<style>
	.player-settings .chrome-chip {
		display: flex;
		justify-content: space-between;
		gap: 1rem;
		padding: 0.75rem 0;
		border: 0;
		font-family: inherit;
		font-size: 0.875rem;
		letter-spacing: normal;
		text-transform: none;
		color: var(--color-foreground);
	}
	/* One width for every choice, so the controls make one column instead of
	   a ragged edge that followed each menu's longest option. */
	.player-settings .chrome-select {
		width: 60%;
		flex-shrink: 0;
		min-height: 2.25rem;
		padding: 0.25rem 0.5rem;
		border: 1px solid var(--color-line);
		border-radius: 0.375rem;
		background: var(--color-background);
	}
	@media (max-width: 767px), (max-height: 500px) {
		.player-settings .chrome-chip {
			align-items: center;
			padding: 0.3rem 0;
			font-size: 0.8125rem;
		}
		.player-settings .chrome-select {
			min-height: 2rem;
			padding: 0.125rem 0.375rem;
			font-size: 0.8125rem;
		}
		.player-settings :global(a) {
			display: none;
		}
	}
	.skip-flash {
		background: rgba(255, 255, 255, 0.1);
		animation: skip-flash 0.7s ease-out forwards;
	}
	@keyframes skip-flash {
		0% { opacity: 0; }
		15% { opacity: 1; }
		70% { opacity: 1; }
		100% { opacity: 0; }
	}
	@media (max-width: 420px) {
		footer > div:last-child { gap: 0; }
	}
	@media (prefers-reduced-motion: reduce) {
		header, footer { transition: none; }
		:global(video::-webkit-media-text-track-container) { transition: none; }
	}

	:global(video::cue) {
		background-color: transparent !important;
		background: transparent !important;
		color: #ffffff !important;
		text-shadow:
			0 0 2px #000000,
			0 0 4px #000000,
			1px 1px 2px #000000,
			-1px -1px 2px #000000,
			1px -1px 2px #000000,
			-1px 1px 2px #000000,
			0 2px 4px #000000 !important;
		font-family: inherit;
		font-weight: 600;
		line-height: 1.35;
	}

	/* Chromium and Safari: the box the cues are laid out in. */
	:global(video::-webkit-media-text-track-container) {
		transform: translateY(calc(-1 * var(--cue-lift, 0px)));
		transition: transform 150ms ease-out;
	}

	:global(.subtitles-bg-box video::cue) {
		background-color: rgba(0, 0, 0, 0.8) !important;
		background: rgba(0, 0, 0, 0.8) !important;
		text-shadow: none !important;
	}

	:global(.subtitles-bg-none video::cue) {
		background-color: transparent !important;
		background: transparent !important;
	}

	:global(.subtitles-size-small video::cue) {
		font-size: 80% !important;
	}

	:global(.subtitles-size-medium video::cue) {
		font-size: 100% !important;
	}

	:global(.subtitles-size-large video::cue) {
		font-size: 125% !important;
	}
</style>
