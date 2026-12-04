<script lang="ts">
	// The Library page's front: one full-bleed card per library in a grid,
	// so every category is reachable in one click or key (1..9) without scrolling.
	import { onMount, type Snippet } from 'svelte';
	import { goto } from '$app/navigation';
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import type { Library } from '$lib/api/types';
	import Skeleton from '$lib/components/primitives/Skeleton.svelte';
	import { cardPicture } from '$lib/stores/frames';
	import { enrichmentCache, ensureEnrichments } from '$lib/stores/media-cache.svelte';
	import { listTitles } from '$lib/stores/titles';
	import { t } from '$lib/i18n';

	let {
		libraries,
		view
	}: {
		libraries: Library[];
		/** The view switch, kept in reach in the sticky band. */
		view?: Snippet;
	} = $props();

	interface Card {
		cover: string;
		total: number;
		failed: boolean;
	}
	let cards = $state<Record<string, Card>>({});

	async function load(lib: Library): Promise<void> {
		try {
			const page = await listTitles({ libraryId: lib.id, limit: 1, sort: 'recent' });
			const first = page.groups[0]?.items[0];
			if (first) await ensureEnrichments([first.id]);
			const cover = first ? cardPicture(first, enrichmentCache.get(first.id) ?? null) : '';
			cards[lib.id] = {
				cover,
				total: page.total >= 0 ? page.total : page.groups.length,
				failed: false
			};
		} catch {
			cards[lib.id] = { cover: '', total: 0, failed: true };
		}
	}

	function onKey(e: KeyboardEvent): void {
		if (e.ctrlKey || e.metaKey || e.altKey) return;
		const target = e.target as HTMLElement | null;
		if (target && (target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName))) return;
		if (document.querySelector('[role="dialog"]')) return;
		if (e.key >= '1' && e.key <= '9') {
			const lib = libraries[Number(e.key) - 1];
			if (lib) {
				e.preventDefault();
				void goto(`/library/${lib.id}`);
			}
		}
	}

	onMount(() => {
		for (const lib of libraries) void load(lib);
	});

	let scrollY = $state(0);
</script>

<svelte:window bind:scrollY onkeydown={onKey} />

<div
	class={[
		'sticky top-12 z-20 -mx-5 mb-6 box-content flex min-h-11 flex-wrap items-center justify-between gap-x-3 gap-y-1 bg-background px-5 py-2 transition-shadow sm:-mx-3 sm:min-h-10 sm:flex-nowrap sm:px-3 md:top-20',
		scrollY > 40 ? 'shadow-[0_12px_16px_-12px_rgba(0,0,0,0.9)]' : ''
	].join(' ')}
>
	<p class="font-mono text-[11px] uppercase tracking-[0.14em] text-muted">
		{t('library.shelfCount', { count: libraries.length })}
	</p>
	{@render view?.()}
</div>

<section aria-label={t('library.shelves')}>
	<div class="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 md:gap-5">
		{#each libraries as lib, idx (lib.id)}
			{@const card = cards[lib.id]}
			<a
				href={`/library/${lib.id}`}
				class="group relative flex aspect-[16/10] flex-col justify-between overflow-hidden rounded-xl bg-surface p-5 ring-1 ring-white/10 transition duration-300 ease-out hover:-translate-y-0.5 hover:ring-white/25 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent sm:p-6"
			>
				{#if !card}
					<Skeleton class="absolute inset-0 rounded-none" />
				{:else if card.cover}
					<img
						src={card.cover}
						alt=""
						aria-hidden="true"
						loading="eager"
						decoding="async"
						referrerpolicy="no-referrer"
						class="absolute inset-0 size-full object-cover opacity-65 transition-transform duration-500 ease-out group-hover:scale-105 group-hover:opacity-80"
					/>
				{/if}
				<div
					class="pointer-events-none absolute inset-0 bg-gradient-to-t from-black/90 via-black/40 to-black/15"
					aria-hidden="true"
				></div>
				<div class="relative flex items-start justify-between gap-2">
					<span class="font-mono text-[11px] uppercase tracking-[0.16em] text-white/70">
						{lib.type || t('nav.library')}
					</span>
					{#if idx < 9}
						<kbd class="hidden border-white/20 bg-black/45 text-white/80 backdrop-blur-sm md:inline-flex">
							{idx + 1}
						</kbd>
					{/if}
				</div>
				<div class="relative flex items-end justify-between gap-3">
					<div class="min-w-0">
						<h2 class="truncate text-xl font-semibold tracking-tight text-white group-hover:text-accent sm:text-2xl">
							{lib.name}
						</h2>
						<p class="mt-1 text-sm text-white/75">
							{#if !card}
								&nbsp;
							{:else if card.failed}
								{t('library.shelfFailed')}
							{:else if card.total === 0}
								{t('library.shelfEmpty')}
							{:else}
								{t('library.titleCount', { count: card.total })}
							{/if}
						</p>
					</div>
					<ChevronRight
						class="size-5 shrink-0 text-white/65 transition-transform group-hover:translate-x-0.5 group-hover:text-white"
						aria-hidden="true"
					/>
				</div>
			</a>
		{/each}
	</div>
</section>
