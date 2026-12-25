<script lang="ts">
	import { when, type Occurrence } from '#lib/automations.svelte.ts';
	import Badge from '#lib/ui/Badge.svelte';

	let { occurrence, zone, current }: { occurrence: Occurrence; zone: string; /** The revision the Automation is on now. */ current: number } = $props();

	const outcomes = { running: 'Sending…', succeeded: 'Sent', failed: 'Failed', uncertain: 'May not have arrived', missed: 'Not sent' };
	const reached = $derived(occurrence.deliveries.filter(({ outcome }) => outcome === 'succeeded').length);
	const errors = $derived([...new Set([...occurrence.steps, ...occurrence.deliveries].flatMap(({ error }) => error ?? []))]);
	const late = $derived(occurrence.dueAt !== undefined && occurrence.startedAt - occurrence.dueAt >= 60_000);
	const detail = $derived.by(() => {
		const { outcome, deliveries } = occurrence;
		if (outcome === 'missed') return 'The Host was off or paused until it was too late to send.';
		if (!deliveries.length) return 'Shown in Stampede. No browser has notifications on.';
		if (outcome === 'running') return `Notifying ${deliveries.length} ${deliveries.length === 1 ? 'browser' : 'browsers'}.`;
		return `Reached ${reached} of ${deliveries.length} ${deliveries.length === 1 ? 'browser' : 'browsers'}.`;
	});
</script>

<div class="occurrence">
	<div class="line">
		<strong class={occurrence.outcome}>{outcomes[occurrence.outcome]}</strong>
		<Badge tone="outline">{occurrence.cause === 'manual' ? 'Run by you' : 'On schedule'}</Badge>
		{#if occurrence.revision !== current}<Badge tone="outline">Revision {occurrence.revision}</Badge>{/if}
	</div>
	<time datetime={new Date(occurrence.startedAt).toISOString()}>{when(occurrence.startedAt, zone)}</time>
	{#if late && occurrence.outcome !== 'missed'}<span>Due {when(occurrence.dueAt!, zone)}</span>{/if}
	<span>{detail}</span>
	{#each errors as error}<span class="error">{error}</span>{/each}
</div>

<style>
	.occurrence {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
		color: var(--muted-fg);
		overflow-wrap: anywhere;
	}

	.line {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	strong {
		color: var(--color-fg);
		font-weight: 600;
	}

	.running {
		color: var(--status-working);
	}

	.succeeded {
		color: var(--status-done);
	}

	.uncertain,
	.missed {
		color: var(--status-waiting);
	}

	.failed,
	.error {
		color: var(--ansi-1);
	}
</style>
