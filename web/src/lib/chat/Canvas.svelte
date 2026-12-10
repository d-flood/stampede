<script lang="ts" module>
	export function canvasName(canvas: string) {
		return canvas.split('/').at(-1)!.replace(/\.html$/, '');
	}
</script>

<script lang="ts">
	import type { Item } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Browsers from '~icons/ph/browsers';

	let { item, onkeep }: { item: Extract<Item, { kind: 'canvas' }>; onkeep?(canvas: string): void } = $props();
</script>

<div class="canvas" class:write={item.write}>
	{#if item.write}<span class="icon"><Browsers /></span>{/if}
	<span class="title">{item.write ? 'Wrote' : 'Edited'} canvas <span class="name">{canvasName(item.canvas)}</span></span>
	{#if !item.write}
		<span class="counts"><span class="added">+{item.added}</span> <span class="removed">−{item.removed}</span></span>
	{/if}
	{#if onkeep && !item.missing}<Button variant="link" onclick={() => onkeep(item.canvas)}>Keep in Project</Button>{/if}
</div>

<style>
	.canvas {
		display: flex;
		align-items: center;
		gap: var(--space-4);
		min-height: var(--target-min);
		padding: 0 var(--space-4);
		overflow: hidden;
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
		background: var(--surface-2);
		font-size: 0.92em;
	}

	.icon {
		display: inline-flex;
		flex: none;
		color: var(--muted-fg);
	}

	.title {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.name,
	.counts {
		font-family: var(--font-mono);
	}

	.counts {
		flex-shrink: 0;
	}

	.counts .added {
		color: var(--git-added);
	}

	.counts .removed {
		color: var(--git-deleted);
	}
</style>
