<script lang="ts">
	import type { Item } from '#lib/device.svelte.ts';

	let { item }: { item: Extract<Item, { kind: 'user' }> } = $props();
</script>

<blockquote>{item.text || `${item.images} attached images`}</blockquote>

<style>
	blockquote {
		max-height: 9rem;
		margin: 0 0 var(--space-4);
		padding: var(--space-3);
		overflow-y: auto;
		border-radius: var(--radius-md);
		background: var(--surface-2);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
</style>
