<script lang="ts">
	import OfflineNotice from '$lib/components/media/OfflineNotice.svelte';
	import Ellipsis from '@lucide/svelte/icons/ellipsis';
	import CircleCheck from '@lucide/svelte/icons/circle-check';
	import RelatedRow from '$lib/components/media/RelatedRow.svelte';
	import FavoriteButton from '$lib/components/social/FavoriteButton.svelte';
	import RatingPill from '$lib/components/social/RatingPill.svelte';
	import ChevronLeft from '@lucide/svelte/icons/chevron-left';
	import { onMount, untrack } from 'svelte';
	import { page } from '$app/state';
	import { afterNavigate, goto } from '$app/navigation';
	import ArrowLeft from '@lucide/svelte/icons/arrow-left';
	import Clapperboard from '@lucide/svelte/icons/clapperboard';
	import Play from '@lucide/svelte/icons/play';
	import RotateCcw from '@lucide/svelte/icons/rotate-ccw';
	import Captions from '@lucide/svelte/icons/captions';
	import Sparkles from '@lucide/svelte/icons/sparkles';
	import Trash2 from '@lucide/svelte/icons/trash-2';
	import type { CatalogItem, ComicInfo, Enrichment, Library, PlaybackPlan, Progress } from '$lib/api/types';
	import { api, ApiError } from '$lib/api';
	import { session } from '$lib/auth/session.svelte';
	import Menu, { type MenuEntry } from '$lib/components/primitives/Menu.svelte';
	import Settings2 from '@lucide/svelte/icons/settings-2';
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import Button from '$lib/components/primitives/Button.svelte';
	import EmptyState from '$lib/components/primitives/EmptyState.svelte';
	import ErrorState from '$lib/components/primitives/ErrorState.svelte';
	import LinkButton from '$lib/components/primitives/LinkButton.svelte';
	import Modal from '$lib/components/primitives/Modal.svelte';
	import Poster from '$lib/components/media/Poster.svelte';
	import ExternalPlayers from '$lib/components/player/ExternalPlayers.svelte';
	import ProgressBar from '$lib/components/media/ProgressBar.svelte';
	import Skeleton from '$lib/components/primitives/Skeleton.svelte';
	import TitleView from '$lib/components/media/TitleView.svelte';
	import TitleSocial from '$lib/components/social/TitleSocial.svelte';
	import TitleTracking from '$lib/components/media/TitleTracking.svelte';
	import SubtitlePanel from '$lib/components/acquire/SubtitlePanel.svelte';
	import { t } from '$lib/i18n';
	import { removalMessage, totalRemovals } from '$lib/utilities/removal';
	import { isTypingTarget } from '$lib/utilities/guards';
	import {
		applyEnrichment,
		ensureEnrichments,
		ensureLibraries,
		itemCache
	} from '$lib/stores/media-cache.svelte';
	import { toasts } from '$lib/stores/toasts.svelte';
	import { errorMessage } from '$lib/utilities/errors';
	import { groupFromEpisodes, type SeriesGroup } from '$lib/utilities/grouping';
	import { formatBytes, formatDate, formatLength, formatRelative, formatTime, timeLeft } from '$lib/utilities/format';
	import { progressRatio } from '$lib/utilities/progress';
	import { loadPreferredPlayer, playbackHref, playExternalClick, type PreferredPlayer } from '$lib/player/external-player';
	import { loadEffectsPolicy, resolveEffect, serverEffectFor } from '$lib/player/effects-policy';
	import { reportCopyCodecs } from '$lib/utilities/capabilities';
	import { isReadable } from '$lib/reader/kinds';
	import ComicInfoPanel from '$lib/components/reader/ComicInfoPanel.svelte';
	import BookInfoPanel from '$lib/components/reader/BookInfoPanel.svelte';
	import DownloadFileButton from '$lib/components/media/DownloadFileButton.svelte';
	import { usePageKeys } from '$lib/stores/page-keys.svelte';
	let preferredPlayer = $state<PreferredPlayer>('browser');
	let origin = $state('');
	function playHref(itemId: string): string { return playbackHref(origin, itemId, preferredPlayer, item?.kind); }

	const id = $derived(page.params.id ?? '');

	let item = $state<CatalogItem | null>(null);
	let enrichment = $state<Enrichment | null>(null);
	let progress = $state<Progress | null>(null);
	let progressMap = $state<Map<string, Progress>>(new Map());
	let plan = $state<PlaybackPlan | null>(null);
	let library = $state<Library | undefined>(undefined);
	let libraries = $state<Library[]>([]);
	// The title's other files. Null means "this is a single-file title"
	// (a movie or a lone special), which renders the plain item page.
	let series = $state<SeriesGroup | null>(null);
	// Come back to with Back: the page returns to where it was. Known here,
	// where the route is drawn for its navigation; the title view below is
	// drawn only once the title has loaded, after the navigation is over.
	let returned = $state(false);
	afterNavigate((nav) => {
		returned = nav.type === 'popstate';
	});
	// What a comic or manga archive says of itself (ComicInfo.xml): its summary
	// and genres stand in the hero when no overlay has them.
	let about = $state<ComicInfo | null>(null);
	let loading = $state(true);
	let error = $state<string | null>(null);
	let notFound = $state(false);

	let enriching = $state(false);
	let resetting = $state(false);
	let confirmRemove = $state(false);
	let removing = $state(false);
	let confirmDeleteFile = $state(false);
	let deletingFile = $state(false);
	let backdropFailedId = $state<string | null>(null);

	// Cover, else poster, else a wide still extracted by the server.
	const backdropSrc = $derived(
		enrichment?.cover ||
			enrichment?.poster ||
			(item ? api.thumbnail.url(item.id, session.token, { at: 'auto', width: 960 }) : '')
	);

	// The picture's size, as people name it (1080p), from the file's own video stream.
	const videoHeight = $derived(plan?.streams?.find((st) => st.type === 'video')?.height ?? 0);

	// One line of what it is: year, length, picture size. Each fact once; the
	// file's size and path are an admin's business (File details).
	const metaSegments = $derived(
		[
			enrichment?.year || item?.year ? String(enrichment?.year || item?.year) : '',
			formatLength(plan?.duration_sec),
			videoHeight ? `${videoHeight}p` : ''
		].filter((segment) => segment !== '')
	);

	/*
	 * `quiet` refreshes what is on screen after an action (a mark, Start
	 * over): the page stays as it is meanwhile, so the focus, the scroll
	 * position and the menu that was used stay where they were, and a
	 * failed refresh says so without replacing the page.
	 */
	let loads = 0;
	async function load(quiet = false): Promise<void> {
		// An answer for a title left meanwhile (another card was opened) is dropped.
		const mine = ++loads;
		const want = id;
		if (!quiet) {
			loading = true;
			error = null;
			notFound = false;
			about = null;
		}
		try {
			const [it, pl, enr, libs, eps, allProgress] = await Promise.all([
				api.catalog.get(want),
				// A comic or manga has no playback plan; the read never blocks the page.
				api.playback.plan(want).catch(() => null),
				api.enrich.get(want),
				ensureLibraries(),
				api.catalog.episodes(want),
				api.me.continueWatching()
			]);
			if (mine !== loads) return;
			item = it;
			itemCache.set(it.id, it);
			plan = pl;
			enrichment = enr;
			if (enr) applyEnrichment(enr);
			libraries = libs;
			library = libs.find((lib) => lib.id === it.library_id);
			progressMap = new Map(allProgress.map((p) => [p.item_id, p]));
			progress = progressMap.get(it.id) ?? null;
			series = eps.items.length > 1 ? groupFromEpisodes(eps.items) : null;
			void prewarmEffectSession();
			if (isReadable(it.kind) && !quiet) {
				void api.reader
					.pages(it.id)
					.then((view) => {
						if (item?.id === it.id) about = view.info ?? null;
					})
					.catch(() => {});
			}
			if (series) await ensureEnrichments(series.items.map((episode) => episode.id));
		} catch (err) {
			if (mine !== loads) return;
			if (quiet) {
				toasts.error(errorMessage(err, t('title.refreshFailed')));
			} else if (err instanceof ApiError && err.kind === 'not-found') {
				notFound = true;
			} else {
				error = errorMessage(err);
			}
		} finally {
			if (mine === loads) loading = false;
		}
	}

	/*
	 * Server-rendered video effects (D-274) transcode, and a transcode's
	 * first segment takes a second or two of encode no matter how fast the
	 * GPU is. When the viewer's policy renders effects on the server this
	 * page warms the session the player will ask for — same file, same
	 * start position, same default options, so the server's session key
	 * comes out identical and the player joins instead of starting over.
	 * The warm start holds no viewer id: if the title is never played the
	 * throttle pauses the encode within half a minute of output and the
	 * idle timeout reclaims the runner soon after, so a browse that goes
	 * nowhere costs a bounded slice of GPU, not a stream slot.
	 * Personalized starts (a remembered audio or embedded subtitle pick)
	 * produce a different key; the warm session is simply unused then.
	 */
	let prewarmed = '';
	async function prewarmEffectSession(): Promise<void> {
		const it = item;
		const pl = plan;
		if (!session.user || !it || !pl?.available || reading || away || prewarmed === it.id) return;
		if (preferredPlayer !== 'browser') return;
		const policy = loadEffectsPolicy(session.user.id);
		if ((policy.renderOn ?? 'client') !== 'server') return;
		const stream = (pl.streams ?? []).find((st) => st.type === 'video');
		const preset = resolveEffect(policy, {
			libraryId: it.library_id,
			libraryType: library?.type ?? '',
			streamIndex: stream?.index ?? 0,
			height: stream?.height ?? 0
		});
		if (preset === 'off') return;
		let offered: string[] | undefined;
		try {
			offered = (await api.playback.options()).effects;
		} catch {
			return;
		}
		const effect = serverEffectFor('server', preset, offered);
		if (!effect) return;
		prewarmed = it.id;
		const copy = reportCopyCodecs(stream);
		void api.playback
			.startTranscode(it.id, {
				video_effect: effect,
				start_sec: resumeAt || undefined,
				video_copy_codecs: copy.length > 0 ? copy : undefined
			})
			.catch(() => undefined);
	}

	onMount(() => {
		origin = window.location.origin;
		if (session.user) preferredPlayer = loadPreferredPlayer(session.user.id);
	});
	// The page follows its id, not its mount: a link from one title to another
	// (a "More in" card, Back between two titles) keeps this route, and loading
	// only on mount left the first title on screen under the second's address.
	// Another route's id (the player's, while this page is left) is not asked for.
	const shownId = $derived(page.route.id === '/item/[id]' ? id : '');
	$effect(() => {
		if (shownId) untrack(() => void load());
	});

	// Comics and manga open in the reader: no plan, no external player (D-085).
	const reading = $derived(isReadable(item?.kind));
	// Missing (a scan's verdict) or offline (its disk away, D-287): nothing to open.
	const away = $derived(!!item?.missing || !!item?.offline);
	const playable = $derived(reading ? !away : plan?.available === true);
	const resumeAt = $derived(
		progress && !progress.completed && progress.position_sec >= (reading ? 2 : 5) ? progress.position_sec : 0
	);
	const title = $derived(enrichment?.title || item?.title || '');

	// Subtitles (admin, docs/slices/acquisition.md Phase 3): the panel
	// covers this file, or every present file of the title; t opens it.
	let subtitlesOpen = $state(false);
	const subtitleItems = $derived(
		reading || !item ? [] : (series ? series.items : [item]).filter((it) => !it.missing && !it.offline).map((it) => it.id)
	);
	function pageKey(e: KeyboardEvent): void {
		if ((e.key !== 't' && e.key !== 'p') || e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return;
		if (isTypingTarget(e.target) || document.querySelector('[role="dialog"]')) return;
		if (e.key === 'p') {
			// The hero's own Play (or Resume, Read) link, so an external player still opens as a click would.
			const play = document.querySelector<HTMLAnchorElement>('a[data-title-play]');
			if (!play) return;
			e.preventDefault();
			play.click();
			return;
		}
		if (!session.isAdmin || subtitleItems.length === 0) return;
		e.preventDefault();
		subtitlesOpen = true;
	}
	// P where the hero has something to open: a title whose files are gone has nothing.
	const canPlay = $derived(series ? series.items.some((i) => !i.missing && !i.offline) : playable || (!away && preferredPlayer !== 'browser'));
	usePageKeys(() => [
		...(canPlay ? [{ keys: ['P'], label: t(reading ? 'pageKeys.titleRead' : 'pageKeys.titlePlay') }] : []),
		...(session.isAdmin && subtitleItems.length > 0 ? [{ keys: ['T'], label: t('pageKeys.subtitles') }] : [])
	]);
	const ratio = $derived(progress ? progressRatio(progress) : 0);

	// What an admin can do with the title, behind one "Manage" menu. The
	// entries act on the item the route opened, so removing one overlay can
	// never strip a sibling episode's metadata.
	const manage = $derived<MenuEntry[]>([
		...(session.isAdmin
			? [{ label: t(enrichment ? 'title.refetchMetadata' : 'title.fetchMetadata'), icon: Sparkles, disabled: enriching, onSelect: () => void fetchMetadata() }]
			: []),
		...(session.isAdmin && subtitleItems.length
			? [{ label: t('acquire.subtitles.itemAction'), icon: Captions, kbd: 't', onSelect: () => (subtitlesOpen = true) }]
			: []),
		...(session.isAdmin && enrichment ? [{ label: t('title.removeMetadata'), icon: Trash2, onSelect: () => (confirmRemove = true) }] : [])
	]);
	const manageSingle = $derived<MenuEntry[]>(
		session.isAdmin && item && !away
			? [...manage, { label: t('title.deleteFile'), icon: Trash2, danger: true, separated: true, onSelect: () => (confirmDeleteFile = true) }]
			: manage
	);
	/*
	 * One "More" holds what is done now and then: starting over and the
	 * marks, then (for administrators, below a line) the file's own
	 * management. The row keeps the main action, the heart, the score,
	 * Open with and Download: eight controls in four styles wrapped.
	 */
	const moreSingle = $derived<MenuEntry[]>([
		...(progress && (progress.position_sec > 0 || progress.completed)
			? [{ label: t('title.startOver'), icon: RotateCcw, onSelect: () => void resetProgress() }]
			: []),
		{
			label: progress?.completed ? (reading ? 'Mark unread' : 'Mark unwatched') : reading ? 'Mark read' : 'Mark watched',
			icon: CircleCheck,
			onSelect: () => void markWatched(!progress?.completed)
		},
		...manageSingle.map((e, i) => (i === 0 ? { ...e, separated: true } : e))
	]);

	async function fetchMetadata(): Promise<void> {
		if (!item || enriching) return;
		enriching = true;
		try {
			const result = await api.enrich.run(item.id);
			enrichment = result;
			applyEnrichment(result);
			toasts.success(`Metadata added from ${result.provider}.`);
		} catch (err) {
			toasts.error(errorMessage(err, 'Could not fetch metadata.'));
		} finally {
			enriching = false;
		}
	}

	async function removeMetadata(): Promise<void> {
		if (!item) return;
		removing = true;
		try {
			await api.enrich.remove(item.id);
			enrichment = null;
			confirmRemove = false;
			toasts.success('Metadata overlay removed.');
		} catch (err) {
			toasts.error(errorMessage(err, 'Could not remove the overlay.'));
		} finally {
			removing = false;
		}
	}

	// File delete (admin): the media bytes go away for every user; the
	// catalog row stays as `missing`, so progress and metadata survive
	// and the item restores itself if the file comes back (D-073). The
	// title has no file left, so it is off the lists (D-301).
	async function deleteFile(): Promise<void> {
		if (!item || deletingFile) return;
		deletingFile = true;
		try {
			const { removal, ...gone } = await api.items.remove(item.id);
			itemCache.set(gone.id, gone);
			toasts.success(removalMessage(1, totalRemovals([removal])));
			await goto('/library');
		} catch (err) {
			toasts.error(t('title.delete.failed', { count: 1, reason: errorMessage(err, t('title.delete.noReason')) }));
			confirmDeleteFile = false;
		} finally {
			deletingFile = false;
		}
	}

	// Marking watched (or not) by hand: anyone may, for a title seen elsewhere.
	let marking = $state(false);
	async function markWatched(done: boolean): Promise<void> {
		if (!item || marking) return;
		marking = true;
		try {
			const dur = plan?.duration_sec ?? progress?.duration_sec ?? 0;
			progress = await api.progress.put(item.id, { position_sec: done ? dur : 0, duration_sec: dur, completed: done });
			toasts.success(done ? (reading ? 'Marked as read.' : 'Marked as watched.') : 'Mark removed.');
		} catch (err) {
			toasts.error(errorMessage(err, 'Could not change the mark.'));
		} finally {
			marking = false;
		}
	}

	async function resetProgress(): Promise<void> {
		if (!item || resetting) return;
		resetting = true;
		const was = progress;
		const id = item.id;
		try {
			progress = await api.progress.put(item.id, {
				position_sec: 0,
				duration_sec: progress?.duration_sec ?? 0,
				completed: false
			});
			toasts.undoable('Back to the start.', () => {
				if (!was) return;
				void api.progress
					.put(id, { position_sec: was.position_sec, duration_sec: was.duration_sec, completed: was.completed })
					.then((p) => {
						if (item?.id === id) progress = p;
					});
			});
		} catch (err) {
			toasts.error(errorMessage(err, 'Could not reset progress.'));
		} finally {
			resetting = false;
		}
	}
</script>

<svelte:head><title>{title || series?.title || 'Item'} — Lain</title></svelte:head>
<svelte:window onkeydown={pageKey} />

{#if loading}
	<div class="space-y-6">
		<Skeleton class="h-56 w-full" />
		<div class="flex gap-6">
			<Skeleton class="h-72 w-48 shrink-0" />
			<div class="flex-1 space-y-3">
				<Skeleton class="h-8 w-2/3" />
				<Skeleton class="h-4 w-1/3" />
				<Skeleton class="h-24 w-full" />
			</div>
		</div>
	</div>
{:else if notFound}
	<EmptyState
		title="That item is gone"
		description="It was removed from the catalog, likely by a scan or library deletion."
	>
		{#snippet icon()}<Clapperboard class="size-6 text-muted" />{/snippet}
		<LinkButton href="/library" variant="secondary">
			<ArrowLeft class="size-4" /> Back to library
		</LinkButton>
	</EmptyState>
{:else if error}
	<ErrorState message={error} retry={() => void load()} />
{:else if series}
	{#key series.key}
		<TitleView group={series} {progressMap} {libraries} {manage} {about} {returned} onProgressChanged={() => void load(true)}>
			{#snippet tracking()}<div class="mt-5 max-w-3xl"><TitleTracking itemId={series?.items[0]?.id ?? id} {reading} /></div>{/snippet}
		</TitleView>
	{/key}
	{#if reading && item}<div class="mt-8">{#if item.kind === 'book'}<BookInfoPanel {item} summary={!enrichment?.synopsis} />{:else}<ComicInfoPanel {item} summary={!!enrichment?.synopsis} />{/if}</div>{/if}
{:else if item}
	<article class="space-y-6">
		<!-- The same hero as a series: the art across the top, fading into
		     the page, with the title, what it is and everything it can do. -->
		<header class="title-hero relative -mx-5 -mt-5 overflow-hidden sm:-mx-8 md:mx-0 md:-mt-28">
			{#if backdropSrc && backdropFailedId !== item.id}
				<img
					src={backdropSrc}
					alt=""
					aria-hidden="true"
					class="hero-monolith-art absolute inset-0 size-full scale-125 object-cover opacity-50 blur-3xl"
					referrerpolicy="no-referrer"
					onerror={() => (backdropFailedId = item?.id ?? null)}
				/>
			{/if}
			<div class="hero-monolith-shade absolute inset-0" aria-hidden="true"></div>
			<!-- On a phone the cover sits beside the name, as on a series page (TitleView);
			     Back is the top bar's (AppShell). -->
			<div class="relative grid w-full grid-cols-[5.5rem_minmax(0,1fr)] items-end gap-x-4 gap-y-5 pb-6 pt-6 md:flex md:min-h-[26rem] md:flex-row md:items-start md:gap-10 md:pb-10 md:pt-32">
				<div class="w-full shrink-0 md:w-52">
					<Poster {item} {enrichment} class="aspect-[2/3] rounded-xl shadow-[0_24px_60px_rgba(0,0,0,0.55)] ring-1 ring-white/10" priority />
				</div>
				<div class="hero-monolith-copy hero-monolith-split min-w-0 flex-1">
					<div class="min-w-0 @container">
					{#if library}
						<a href={`/library/${library.id}`} class="mb-3 inline-flex items-center gap-1 text-sm text-foreground/70 hover:text-foreground max-md:hidden">
							<ChevronLeft class="size-4" aria-hidden="true" /> {library.name}
						</a>
					{/if}
					{#if metaSegments.length > 0}
						<p class="text-sm font-medium text-foreground/80">{metaSegments.join(' · ')}</p>
					{/if}
					<h1 class="title-hero-name mt-3 text-foreground">{title}</h1>
					{#if (enrichment?.genres ?? about?.genres)?.length}
						<ul class="mt-4 flex flex-wrap gap-x-2 gap-y-1 text-sm text-foreground/70" aria-label="Genres">
							{#each (enrichment?.genres ?? about?.genres ?? []).slice(0, 4) as genre, i (genre)}
								<li>{#if i > 0}<span class="mr-2 text-muted" aria-hidden="true">·</span>{/if}{genre}</li>
							{/each}
						</ul>
					{/if}

					</div>
					<div class="max-md:col-span-2">
					<!-- The primary action sits directly under the title, above the
					     optional prose, so it is on screen on arrival at 320x568. -->
					<div class="title-actions flex flex-wrap items-center gap-x-2 gap-y-3 md:mt-6">
						{#if playable || (!away && preferredPlayer !== 'browser')}
							<LinkButton href={playHref(item.id)} size="rowMain" class="max-md:w-[calc(100%-3.25rem)]" data-title-play aria-keyshortcuts="p" onclick={(e) => playExternalClick(e, item!.id, reading ? 'browser' : preferredPlayer)}>
								{#if progress?.completed}<RotateCcw class="size-4" aria-hidden="true" />{:else}<Play class="size-4 fill-current" />{/if}
								{reading
									? resumeAt > 0
										? t('title.continueFromPage', { page: Math.floor(resumeAt) })
										: progress?.completed
											? t('title.readAgain')
											: t('title.read')
									: resumeAt > 0
										? `Resume from ${formatTime(resumeAt)}`
										: progress?.completed
											? t('title.watchAgain')
											: t('title.play')}
							<kbd class="ms-1 opacity-70">P</kbd>
						</LinkButton>
						{:else}
							<Button size="rowMain" class="max-md:w-[calc(100%-3.25rem)]" disabled title={item.missing ? 'The file is no longer on disk' : item.offline === 'library' ? t('unreachable.play') : (plan?.reason ?? 'Not playable in the browser')}>
								<Play class="size-4" /> Play
							</Button>
						{/if}
						<!-- The heart keeps the main action's row, on a phone too. -->
						<FavoriteButton />
						<RatingPill />
						{#if !away && !reading}<span class="max-md:hidden"><ExternalPlayers itemId={item.id} variant="tonal" size="row" /></span>{/if}
						{#if !away}<DownloadFileButton items={[item]} hotkey variant="tonal" size="row" label={t('download.one')} />{/if}
						<Menu label={t('title.more')} hint={t('title.moreHint')} entries={moreSingle} variant="tonal" size="row" compact>
							{#snippet icon()}<Ellipsis class="size-4" aria-hidden="true" />{/snippet}
						</Menu>
					</div>

					{#if progress && ratio > 0 && !progress.completed}
						<div class="mt-4 max-w-sm space-y-1.5">
							<ProgressBar {ratio} class="bg-surface-active" />
							<p class="text-xs text-muted">
								{#if reading}
									{t('browse.pageOf', { page: Math.floor(progress.position_sec), pages: Math.floor(progress.duration_sec) })}
								{:else}
									{timeLeft(progress.position_sec, progress.duration_sec)}
								{/if}
							</p>
						</div>
					{:else if progress?.completed}
						<!-- Finished: said where the eye is, as the library's card marks it; the button above starts it again. -->
						<p class="mt-3 flex items-center gap-1.5 text-sm text-muted">
							<CircleCheck class="size-4 text-foreground/80" aria-hidden="true" />
							{progress.updated_at
								? t(reading ? 'title.readWhen' : 'title.watchedWhen', { when: formatRelative(progress.updated_at) })
								: t(reading ? 'title.read' : 'title.watched')}
						</p>
					{/if}

					{#if enrichment?.synopsis || about?.summary}
						<p class="mt-5 max-w-2xl font-serif text-lg leading-6 text-foreground/75 sm:text-xl sm:leading-7">{enrichment?.synopsis || about?.summary}</p>
					{/if}
					<!-- The title on the viewer's linked lists (D-289): status, progress and score, set from here. -->
					<div class="mt-5 max-w-3xl"><TitleTracking itemId={item.id} {reading} /></div>
					<!-- Where the file is and where its metadata came from: an admin's
					     business, folded away from the page everyone reads. Under the
					     title's own lines: below the hero it floated alone in the gap
					     before the next rail. -->
					{#if session.isAdmin}
						<details class="mt-4 max-w-3xl text-sm text-muted">
							<summary class="group/sum -ml-1 inline-flex min-h-9 cursor-pointer list-none items-center gap-1.5 rounded-md px-1 font-mono text-[11px] uppercase tracking-[0.16em] text-foreground/75 hover:text-foreground [&::-webkit-details-marker]:hidden">
								<ChevronRight class="size-3.5 transition-transform [details[open]_&]:rotate-90" aria-hidden="true" />{t('title.fileDetails')}
							</summary>
							<dl class="mt-2 space-y-1.5 border-l border-line pl-4 text-xs">
								{#if enrichment?.title && enrichment.title !== item.title}
									<div><dt class="inline text-muted">{t('title.indexedAs')}</dt> <dd class="inline text-foreground">“{item.title}”</dd></div>
								{/if}
								{#if enrichment}
									<div><dt class="inline text-muted">{t('title.metadataFrom')}</dt> <dd class="inline text-foreground">{enrichment.provider}{#if enrichment.fetched_at}{' · '}{formatDate(enrichment.fetched_at)}{/if}</dd></div>
								{/if}
								{#if item.size > 0}<div><dt class="inline text-muted">{t('title.fileSize')}</dt> <dd class="inline text-foreground">{formatBytes(item.size)}</dd></div>{/if}
								<div><dt class="sr-only">{t('title.filePath')}</dt> <dd class="break-all font-mono text-[11px]">{item.file_path}</dd></div>
							</dl>
						</details>
					{/if}
					</div>
				</div>
			</div>
		</header>

		{#if item.offline && !item.missing}
			<OfflineNotice reason={item.offline} library={library?.name ?? ''} />
		{:else if item.missing}
			<div class="max-w-2xl rounded-card border border-danger/25 bg-danger/5 px-4 py-3 text-sm">
				<p class="font-medium text-danger">The file is no longer on disk.</p>
				<p class="mt-1 text-muted">
					It stays in the catalog so progress and metadata are preserved. If the file comes
					back under {library?.name ?? 'its library'}, it becomes playable again on its own.
				</p>
			</div>
		{:else if !playable && !reading}
			<div class="max-w-2xl rounded-card border border-warning/25 bg-warning/5 px-4 py-3 text-sm">
				<p class="font-medium text-warning">The browser cannot play this file directly.</p>
				<p class="mt-1 text-muted">
					{plan?.reason ?? 'No compatible playback plan is available.'}
					{#if session.isAdmin}
						The transcoder is unavailable; the desktop/CLI client plays it as-is.
					{:else}
						Ask an administrator, or use the desktop/CLI client.
					{/if}
				</p>
			</div>
		{/if}

		{#if reading}{#if item.kind === 'book'}<BookInfoPanel {item} summary={!enrichment?.synopsis} />{:else}<ComicInfoPanel {item} summary={!!enrichment?.synopsis} />{/if}{/if}

	</article>
{/if}

{#if !loading && !notFound && !error && item}
	<RelatedRow libraryId={item.library_id} exclude={series ? series.items.map((i) => i.id) : [item.id]} heading={library ? `More in ${library.name}` : 'More like this'} />
{/if}

<!-- Social slice (docs/slices/social.md): ratings, comments, sharing for the work. -->
{#if !loading && !notFound && !error && item}
	<div class="mt-12"><TitleSocial target={{ item_id: item.id }} /></div>
{/if}

{#if session.isAdmin && subtitleItems.length}
	<SubtitlePanel bind:open={subtitlesOpen} itemIds={subtitleItems} title={series?.title || title} />
{/if}

<Modal bind:open={confirmRemove} title="Remove metadata overlay?" description="Identity, progress and files are untouched — only the fetched artwork and description go away.">
	{#snippet footer()}
		<Button variant="ghost" onclick={() => (confirmRemove = false)}>Cancel</Button>
		<Button variant="danger" loading={removing} onclick={() => void removeMetadata()}>
			Remove overlay
		</Button>
	{/snippet}
	<p class="text-sm text-muted">
		Provider: <span class="text-foreground">{enrichment?.provider}</span>. You can fetch it again later.
	</p>
</Modal>

<Modal bind:open={confirmDeleteFile} title={t('title.delete.confirmTitle', { count: 1 })} description={t('title.delete.confirmBody')}>
	{#snippet footer()}
		<Button variant="ghost" disabled={deletingFile} onclick={() => (confirmDeleteFile = false)}>{t('common.cancel')} <kbd class="ms-1 font-mono text-[10px] text-muted">Esc</kbd></Button>
		<Button data-autofocus variant="danger" loading={deletingFile} onclick={() => void deleteFile()}>
			{t('title.delete.confirm', { count: 1 })} <kbd class="ms-1 font-mono text-[10px] opacity-70">Enter</kbd>
		</Button>
	{/snippet}
	<p class="break-all font-mono text-xs text-muted">{item?.file_path}</p>
	{#if item?.size}<p class="font-mono text-xs text-foreground">{t('title.delete.confirmSize', { size: formatBytes(item.size) })}</p>{/if}
	<p class="text-sm text-muted">{t('title.delete.irreversible')}</p>
</Modal>
