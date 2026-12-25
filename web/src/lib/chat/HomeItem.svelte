<script lang="ts">
	import Card from '#lib/ui/Card.svelte';
	import type { Component, Snippet } from 'svelte';

	/** Points from a Chat to something kept at Home. */
	let { icon: Icon, name, summary, children }: { icon: Component; name: string; summary: string; children?: Snippet } = $props();

	const id = $props.id();
</script>

<Card element="div" role="group" aria-labelledby="{id}-name">
	<div class="item">
		<span class="icon"><Icon aria-hidden="true" /></span>
		<div class="text">
			<h4 id="{id}-name">{name}</h4>
			<p>{summary}</p>
		</div>
		{#if children}<div class="actions">{@render children()}</div>{/if}
	</div>
</Card>

<style>
	.item {
		display: flex;
		flex-wrap: wrap;
		align-items: flex-start;
		gap: var(--space-2);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
	}

	.icon {
		display: inline-flex;
		flex: none;
		align-items: center;
		height: 1lh;
		color: var(--muted-fg);
	}

	.text {
		flex: 1 1 14rem;
		min-width: 0;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}

	.actions:empty {
		display: none;
	}

	h4,
	p {
		margin: 0;
		overflow-wrap: anywhere;
	}

	h4 {
		font-size: inherit;
		font-weight: 600;
	}

	p {
		color: var(--muted-fg);
	}
</style>
