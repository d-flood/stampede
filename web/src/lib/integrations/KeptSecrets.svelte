<script lang="ts">
	import { decide, type Revision } from '#lib/integrations.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';

	/** A removed server whose secrets the user kept. */
	let { integrationId, kept }: { integrationId: string; kept: Revision } = $props();

	const id = $props.id();
	let error = $state<string>();
	let busy = $state(false);

	async function forget() {
		busy = true;
		error = undefined;
		try {
			await decide(integrationId, { action: 'forget', revision: kept.revision });
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<Card element="div" role="group" aria-labelledby="{id}-name">
	<div class="kept">
		<h4 id="{id}-name">{kept.name}</h4>
		<p>You removed this and kept {kept.kind === 'server' ? kept.credentials.join(', ') : 'its secrets'} on this Host. Nothing uses {kept.kind === 'server' && kept.credentials.length === 1 ? 'it' : 'them'}.</p>
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
		<div><Button tone="danger" variant="ghost" disabled={busy} {busy} onclick={forget}>Delete secrets</Button></div>
	</div>
</Card>

<style>
	.kept {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
		overflow-wrap: anywhere;
	}

	h4,
	p {
		margin: 0;
	}

	h4 {
		font-size: inherit;
		font-weight: 600;
	}

	p {
		color: var(--muted-fg);
	}
</style>
