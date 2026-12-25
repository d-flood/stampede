<script lang="ts">
	import { placeName, when, type Occurrence } from '#lib/automations.svelte.ts';
	import Badge from '#lib/ui/Badge.svelte';

	let { occurrence, zone, current }: { occurrence: Occurrence; zone: string; /** The revision the Automation is on now. */ current: number } = $props();

	const outcomes = { running: 'Sending…', succeeded: 'Sent', failed: 'Failed', uncertain: 'May not have arrived', missed: 'Not sent', redirected: 'Redirected' };
	const delivered = { ...outcomes, running: 'Delivering…', succeeded: 'Delivered', failed: 'Not delivered' };
	const pushes = $derived(occurrence.deliveries.filter(({ to }) => !to));
	const report = $derived(occurrence.deliveries.find(({ to, outcome }) => to && outcome !== 'redirected'));
	const outcome = $derived(report?.outcome ?? occurrence.outcome);
	const reached = $derived(pushes.filter(({ outcome }) => outcome === 'succeeded').length);
	const redirected = $derived(occurrence.deliveries.filter(({ outcome }) => outcome === 'redirected'));
	const errors = $derived([...new Set([...occurrence.steps, ...occurrence.deliveries.filter(({ outcome }) => outcome !== 'redirected')].flatMap(({ error }) => error ?? []))]);
	const late = $derived(occurrence.dueAt !== undefined && occurrence.startedAt - occurrence.dueAt >= 60_000);
	const detail = $derived.by(() => {
		const browsers = `${pushes.length} ${pushes.length === 1 ? 'browser' : 'browsers'}`;
		if (report) {
			const place = placeName(report.to!);
			const tried = report.attempt > 1 ? ` Tried ${report.attempt} times.` : '';
			const pushed = pushes.length ? ` Notified ${reached} of ${browsers}.` : '';
			if (outcome === 'succeeded') return `Left in ${place}.${pushed}`;
			return outcome === 'running' ? `Leaving it in ${place}.` : `Meant for ${place}.${tried}${pushed}`;
		}
		if (outcome === 'missed') return 'The Host was off or paused until it was too late to send.';
		if (!pushes.length) return 'Shown in Stampede. No browser has notifications on.';
		if (outcome === 'running') return `Notifying ${browsers}.`;
		return `Reached ${reached} of ${browsers}.`;
	});
</script>

<div class="occurrence">
	<div class="line">
		<strong class={outcome}>{(report ? delivered : outcomes)[outcome]}</strong>
		<Badge tone="outline">{occurrence.cause === 'manual' ? 'Run by you' : 'On schedule'}</Badge>
		{#if occurrence.revision !== current}<Badge tone="outline">Revision {occurrence.revision}</Badge>{/if}
	</div>
	<time datetime={new Date(occurrence.startedAt).toISOString()}>{when(occurrence.startedAt, zone)}</time>
	{#if late && occurrence.outcome !== 'missed'}<span>Due {when(occurrence.dueAt!, zone)}</span>{/if}
	<span>{detail}</span>
	{#each redirected as { to }}<span>First meant for {placeName(to!)}.</span>{/each}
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
