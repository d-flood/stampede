<script lang="ts">
	import { act, type Action, type Place, type Undelivered } from '#lib/automations.svelte.ts';
	import Destination from '#lib/automations/Destination.svelte';
	import Occurrence from '#lib/automations/Occurrence.svelte';
	import Button from '#lib/ui/Button.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';

	let { incident, automation, zone, current, calls = false }: { incident: Undelivered; automation: string; zone: string; current: number; calls?: boolean } = $props();

	const occurrence = $derived(incident.occurrence.id);
	const all = $derived(incident.reports > 1 ? `all ${incident.reports}` : '');
	const trying = $derived(incident.occurrence.deliveries.some(({ to, outcome }) => to && outcome === 'running'));

	let pending = $state<'retry' | 'redirect' | 'dismiss'>();
	let error = $state<string>();
	let choosing = $state(false);
	let to = $state<Place>();

	async function perform(kind: typeof pending, action: Action) {
		if (pending) return;
		pending = kind;
		error = undefined;
		try {
			await act(automation, action);
			if (kind === 'redirect') choosing = false;
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			pending = undefined;
		}
	}
</script>

<div class="held" role="group" aria-label="Undelivered">
	<Occurrence occurrence={incident.occurrence} {zone} {current} {calls} />
	{#if incident.reports > 1}<p>This holds up {incident.reports} reports.</p>{/if}
	{#if incident.dismissed}<p>Dismissed. More like it stay out of the Attention list until a report gets through.</p>{/if}
	{#if choosing}<Destination label="Deliver {all || 'it'} to" {automation} bind:to />{/if}
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	<div class="actions">
		{#if choosing}
			<Button variant="primary" disabled={!to || !!pending || trying} busy={pending === 'redirect'} onclick={() => perform('redirect', { action: 'deliver', occurrence, to })}>Deliver</Button>
			<Button variant="ghost" disabled={pending === 'redirect'} onclick={() => ((choosing = false), (error = undefined))}>Back</Button>
		{:else}
			<Button variant="primary" disabled={!!pending || trying} busy={pending === 'retry' || trying} onclick={() => perform('retry', { action: 'deliver', occurrence })}>Retry delivery</Button>
			<Button disabled={!!pending || trying} onclick={() => ((choosing = true), (to = undefined))}>Deliver elsewhere…</Button>
			{#if !incident.dismissed}<Button variant="ghost" disabled={!!pending} onclick={() => perform('dismiss', { action: 'dismiss', occurrence })}>Dismiss</Button>{/if}
		{/if}
	</div>
</div>

<style>
	.held {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
	}

	p {
		margin: 0;
		color: var(--muted-fg);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
