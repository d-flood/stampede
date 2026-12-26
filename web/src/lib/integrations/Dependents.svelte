<script lang="ts">
	import { openAutomations, statuses } from '#lib/automations.svelte.ts';
	import { integrationsView, type Dependent } from '#lib/integrations.svelte.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import type { Snippet } from 'svelte';

	/** The Automations that would call an integration, and what a change to it does to them. */
	let { dependents, children }: { dependents: Dependent[]; children: Snippet } = $props();

	const id = $props.id();

	function open(automation: string) {
		integrationsView.open = false;
		openAutomations(automation);
	}
</script>

<section aria-labelledby="{id}-title">
	<h5 id="{id}-title">Automations that use it</h5>
	<p>{@render children()}</p>
	<ul>
		{#each dependents as { id, label, status, held } (id)}
			<li>
				<div class="text">
					<span>{label}</span>
					<Badge tone="outline">{statuses[status]}</Badge>
					{#if held}<small>{held}</small>{/if}
				</div>
				<Button size="sm" aria-label="Open {label}" onclick={() => open(id)}>Open</Button>
			</li>
		{/each}
	</ul>
</section>

<style>
	section,
	ul {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
		margin: 0;
		padding: 0;
		list-style: none;
	}

	li {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-4);
	}

	.text {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-1) var(--space-2);
		min-width: 0;
		overflow-wrap: anywhere;
	}

	h5,
	p {
		margin: 0;
	}

	h5 {
		font-size: inherit;
		font-weight: 500;
	}

	p,
	small {
		color: var(--muted-fg);
	}

	small {
		flex-basis: 100%;
		font-size: var(--font-size-sm);
	}
</style>
