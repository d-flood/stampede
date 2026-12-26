<script lang="ts">
	import { copyFromClick, hasCopyDelegate } from '#lib/chat/copy-delegate.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { renderCopyable, renderStreaming, renderUnattended } from '#lib/chat/markdown.ts';
	import type { Item } from '#lib/device.svelte.ts';
	import { untrack } from 'svelte';
	import { on } from 'svelte/events';

	let { item, active = true, unattended = false }: { item: Extract<Item, { kind: 'text' }>; active?: boolean; /** Whether its Agent wrote it with nobody watching. */ unattended?: boolean } = $props();

	const STREAM_INTERVAL_MS = 66;
	let framed = $state.raw(untrack(() => ({ text: item.text, streaming: item.streaming })));
	let lastRender = 0;
	$effect(() => {
		if (!active) return;
		if (!item.streaming) {
			if (item.text !== framed.text || framed.streaming) framed = { text: item.text, streaming: false };
			return;
		}
		if (item.text !== framed.text) {
			const elapsed = performance.now() - lastRender;
			let frame = 0;
			const commit = () => {
				lastRender = performance.now();
				framed = { text: item.text, streaming: item.streaming };
			};
			if (elapsed >= STREAM_INTERVAL_MS) {
				frame = requestAnimationFrame(commit);
				return () => cancelAnimationFrame(frame);
			}
			const timer = setTimeout(() => {
				frame = requestAnimationFrame(commit);
			}, STREAM_INTERVAL_MS - elapsed);
			return () => {
				clearTimeout(timer);
				cancelAnimationFrame(frame);
			};
		}
	});

	const delegated = hasCopyDelegate();
	const streamed = $derived(framed.streaming ? renderStreaming(framed.text, hostInfo()) : undefined);
	const streamPrefix = $derived(streamed?.prefix ?? '');
	const streamPlain = $derived(streamed?.plainTail ?? '');
	const streamTail = $derived(streamed?.tail ?? '');
	const html = $derived(framed.streaming ? '' : unattended ? renderUnattended(framed.text) : renderCopyable(framed.text, true, hostInfo()));

	function attachCopy(node: HTMLElement) {
		if (delegated) return;
		return on(node, 'click', copyFromClick);
	}
</script>

<div class="text" class:streaming={item.streaming} class:split={!!streamed} class:commentary={item.phase === 'commentary'} {@attach attachCopy}>
	{#if streamed}
		{#if streamPrefix}<div class="part">{@html streamPrefix}</div>{/if}
		<div class="part tail">{#if streamPlain}<p>{streamPlain}</p>{:else}{@html streamTail}{/if}</div>
	{:else}
		{@html html}
	{/if}
</div>

<style>
	.text {
		font-family: var(--font-chat);
		font-size: var(--font-size-chat);
		overflow-wrap: anywhere;
	}

	.commentary {
		color: color-mix(in oklab, var(--color-fg) 76%, var(--color-bg));
		font-size: calc(0.95 * var(--font-size-chat));
	}

	.text :global(:is(p, ul, ol, pre, blockquote, .table, .code-block)) {
		margin: 0 0 var(--space-3);
	}

	.text :global(:is(h1, h2, h3, h4, h5, h6)) {
		margin: var(--space-8) 0 var(--space-3);
		font-size: 1em;
		font-weight: 600;
		line-height: 1.25;
	}

	.part {
		display: block;
	}

	.text > :global(:first-child),
	.text > .part:first-child > :global(:first-child) {
		margin-top: 0;
	}

	.text > :global(:last-child),
	.text > .part:last-child > :global(:last-child) {
		margin-bottom: 0;
	}

	.text :global(h1) {
		font-size: 1.5em;
	}

	.text :global(h2) {
		font-size: 1.3em;
	}

	.text :global(h3) {
		font-size: 1.12em;
	}

	.text :global(:is(h5, h6)) {
		color: var(--muted-fg);
	}

	.text :global(:is(ul, ol)) {
		padding-left: 1.5em;
	}

	.text :global(code) {
		padding: 1px var(--space-1);
		border-radius: var(--radius-md);
		background: var(--surface-2);
		font-family: var(--font-mono);
		font-size: 0.85em;
	}

	.text :global(pre) {
		overflow-x: auto;
		tab-size: 4;
		padding: var(--space-3);
		border-radius: var(--radius-lg);
		background: var(--surface-1);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	.text :global(pre code) {
		padding: 0;
		background: none;
		font-size: var(--font-size-code);
	}

	.text :global(.code-block) {
		display: flex;
		align-items: flex-start;
		border-radius: var(--radius-lg);
		background: var(--surface-1);
	}

	.text :global(.code-block pre) {
		flex: 1;
		min-width: 0;
		margin: 0;
	}

	.text :global(.copy) {
		display: inline-grid;
		place-items: center;
		padding: 1px;
		border: none;
		border-radius: var(--radius-sm);
		background: none;
		color: var(--muted-fg);
		font-size: 0.92em;
		vertical-align: text-bottom;
		cursor: pointer;
		transition:
			background var(--dur-fast),
			color var(--dur-fast);
	}

	.text :global(.code-block .copy) {
		flex: none;
		min-width: var(--target-min);
		min-height: var(--target-min);
		margin: var(--space-1);
		font-size: 1em;
	}

	.text :global(.copy:hover) {
		background: var(--hover);
		color: var(--color-fg);
	}

	.text :global(.copy:focus-visible) {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	.text :global(.copy[data-copied]) {
		color: var(--status-done);
	}

	.text :global(:is(.copy > :last-child, .copy[data-copied] > :first-child)) {
		display: none;
	}

	.text :global(.copy[data-copied] > :last-child) {
		display: block;
	}

	.text :global(blockquote) {
		padding-left: var(--space-3);
		border-left: 2px solid var(--border);
		color: var(--muted-fg);
	}

	.text :global(.table) {
		max-width: 100%;
		margin-block: var(--space-4);
		overflow-x: auto;
		overflow-wrap: normal;
		font: var(--font-size-table, var(--font-size-chat-sm))/1.4 var(--font-ui);
		font-variant-numeric: tabular-nums;
	}

	.text :global(table) {
		width: 100%;
		border-collapse: collapse;
	}

	.text :global(:is(th, td)) {
		padding: var(--space-3);
		border-bottom: var(--border-width) solid var(--border);
		vertical-align: top;
	}

	@media (pointer: coarse) and ((max-width: 767px) or (max-height: 767px)) {
		.text :global(:is(th, td)) {
			white-space: nowrap;
		}
	}

	.text :global(th) {
		color: var(--muted-fg);
		font-weight: 500;
		border-color: var(--border-strong);
		text-align: start;
	}

	.text :global(:is(th, td):first-child) {
		padding-left: 0;
		font-weight: 500;
	}

	.text :global(a) {
		color: var(--accent);
	}

	.text :global(a.file svg) {
		width: 0.85em;
		height: 0.85em;
		margin-right: 0.15em;
		vertical-align: -0.125em;
	}

	.streaming:not(.split) > :global(:last-child)::after,
	.streaming.split > .tail > :global(:last-child)::after {
		content: '';
		display: inline-block;
		width: 0.5em;
		height: 1em;
		margin-left: 2px;
		background: var(--status-working);
		vertical-align: text-bottom;
	}
</style>
