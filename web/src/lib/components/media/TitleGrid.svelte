<script lang="ts">
	/*
	 * A grid of titles, each card in the shape of its own picture: a poster
	 * or a cover upright in one column, a wide still across two (the whole
	 * row on a phone), in the set's order, as the Android app lays them
	 * out. A card starts in the shape known before its picture loads (the
	 * set's held `shapeOf`) and takes the picture's measured shape once it
	 * has loaded, so an upright cover is never boxed in a wide frame. The
	 * grid used to be split in two parts by shape under small labels
	 * ("Posters and covers", "Widescreen"): one title list read as two.
	 * Arrows move by where the cards sit (see `gridKeys`).
	 */
	import type { Progress } from '$lib/api/types';
	import { enrichmentCache } from '$lib/stores/media-cache.svelte';
	import { cardShape, type Shape } from '$lib/stores/shapes.svelte';
	import { gridKeys } from '$lib/utilities/grid-nav';
	import type { SeriesGroup } from '$lib/utilities/grouping';
	import MediaCard from './MediaCard.svelte';
	import ShowCard from './ShowCard.svelte';
	import { framedGrid, WIDE_CELL } from './grid';

	let {
		groups,
		shapeOf,
		limit = Infinity,
		dense = false,
		progressOf = undefined,
		above = undefined,
		eager = 6,
		cardClass = '',
		id = undefined,
		element = $bindable(null),
		onclick = undefined
	}: {
		/** Every title of the set, in its order. */
		groups: SeriesGroup[];
		/** The shape of a title's picture before it loads, held for the set (see `shapesNow`). */
		shapeOf: (group: SeriesGroup) => Shape;
		/** How many cards are drawn. */
		limit?: number;
		dense?: boolean;
		progressOf?: (id: string) => Progress | undefined;
		/** Where an up arrow from the first row goes (the field the titles came from). */
		above?: () => HTMLElement | null | undefined;
		/** How many of the first cards load their pictures at once. */
		eager?: number;
		/** Classes for each card's cell (scroll margins under sticky bars). */
		cardClass?: string;
		id?: string;
		element?: HTMLElement | null;
		onclick?: () => void;
	} = $props();

	const shown = $derived(groups.slice(0, Math.max(0, limit)));
	const lookup = (key: string) => enrichmentCache.get(key);
	/** The card's shape: its picture's as measured, else the one held for the set. */
	const shapeFor = (group: SeriesGroup): Shape => cardShape(group, lookup, shapeOf(group));
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div {id} bind:this={element} class={[framedGrid('portrait', dense), cardClass].join(' ')} data-cards onkeydown={(e) => gridKeys(e, above)} {onclick}>
	{#each shown as group, i (group.key)}
		{@const shape = shapeFor(group)}
		{@const first = i < eager}
		<div class={shape === 'landscape' ? WIDE_CELL : ''} data-shape={shape}>
			{#if group.count > 1}
				<ShowCard {group} frame={shape} {progressOf} priority={first} />
			{:else}
				<MediaCard
					item={group.items[0]}
					single
					enrichment={enrichmentCache.get(group.items[0].id) ?? null}
					progress={progressOf?.(group.items[0].id) ?? null}
					priority={first}
					frame={shape}
				/>
			{/if}
		</div>
	{/each}
</div>
