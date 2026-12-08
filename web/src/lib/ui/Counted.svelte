<script lang="ts">
	import Badge from '#lib/ui/Badge.svelte';
	import type { Snippet } from 'svelte';

	let { count, title, children }: { count: number; title?: string; children: Snippet } = $props();
</script>

<span class="counted">
	{@render children()}
	{#if count}<span class="count" {title}><Badge tone="waiting" small>{count}</Badge></span>{/if}
</span>

<style>
	.counted {
		position: relative;
		display: inline-grid;
	}

	.count {
		position: absolute;
		top: calc(-1 * var(--space-1));
		right: calc(-1 * var(--space-1));
		border-radius: var(--radius-pill);
		box-shadow: 0 0 0 calc(2 * var(--border-width)) var(--canvas);
		pointer-events: none;
	}
</style>
