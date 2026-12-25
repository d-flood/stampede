<script lang="ts">
	import { placeName, when, type Occurrence } from '#lib/automations.svelte.ts';
	import Source from '#lib/integrations/Source.svelte';
	import Badge from '#lib/ui/Badge.svelte';

	let { occurrence, zone, current, calls = false }: { occurrence: Occurrence; zone: string; /** The revision the Automation is on now. */ current: number; /** Whether the Automation calls an integration. */ calls?: boolean } = $props();

	const outcomes = { running: 'Sending…', succeeded: 'Sent', failed: 'Failed', uncertain: 'May not have arrived', missed: 'Not sent', blocked: 'Not sent', redirected: 'Redirected' };
	const delivered = { ...outcomes, running: 'Delivering…', succeeded: 'Delivered', failed: 'Not delivered' };
	const called = { ...outcomes, running: 'Under way…', succeeded: 'Done', uncertain: 'May have happened', missed: 'Not done', blocked: 'Not done' };
	const step = $derived(occurrence.steps[0]?.step);
	const call = $derived(step?.kind === 'call' ? step : undefined);
	const evidence = $derived(occurrence.steps[0]?.evidence);
	const pushes = $derived(occurrence.deliveries.filter(({ to }) => !to));
	const report = $derived(occurrence.deliveries.find(({ to, outcome }) => to && outcome !== 'redirected'));
	const outcome = $derived((!call && report?.outcome) || occurrence.outcome);
	const reached = $derived(pushes.filter(({ outcome }) => outcome === 'succeeded').length);
	const redirected = $derived(occurrence.deliveries.filter(({ outcome }) => outcome === 'redirected'));
	const errors = $derived([...new Set([...occurrence.steps, ...occurrence.deliveries.filter(({ outcome }) => outcome !== 'redirected')].flatMap(({ error }) => error ?? []))]);
	const late = $derived(occurrence.dueAt !== undefined && occurrence.startedAt - occurrence.dueAt >= 60_000);
	const detail = $derived.by(() => {
		const browsers = `${pushes.length} ${pushes.length === 1 ? 'browser' : 'browsers'}`;
		if (call) {
			const pushed = pushes.length ? `Notified ${reached} of ${browsers}.` : '';
			if (outcome === 'running') return `Using ${call.name}.`;
			if (outcome === 'missed') return 'The Host was off or paused until it was too late.';
			if (outcome === 'blocked') return `Nothing was sent to ${call.name}. ${pushed}`;
			if (!report) return pushed;
			const place = placeName(report.to!);
			return `${report.outcome === 'succeeded' ? `Its answer was left in ${place}.` : report.outcome === 'running' ? `Leaving its answer in ${place}.` : `Its answer didn’t reach ${place}.`} ${pushed}`;
		}
		if (report) {
			const place = placeName(report.to!);
			const tried = report.attempt > 1 ? ` Tried ${report.attempt} times.` : '';
			const pushed = pushes.length ? ` Notified ${reached} of ${browsers}.` : '';
			if (outcome === 'succeeded') return `Left in ${place}.${pushed}`;
			return outcome === 'running' ? `Leaving it in ${place}.` : `Meant for ${place}.${tried}${pushed}`;
		}
		if (outcome === 'missed') return `The Host was off or paused until it was too late${calls ? '' : ' to send'}.`;
		if (!pushes.length) return 'Shown in Stampede. No browser has notifications on.';
		if (outcome === 'running') return `Notifying ${browsers}.`;
		return `Reached ${reached} of ${browsers}.`;
	});
</script>

<div class="occurrence">
	<div class="line">
		<strong class={outcome}>{(calls ? called : report ? delivered : outcomes)[outcome]}</strong>
		<Badge tone="outline">{occurrence.cause === 'manual' ? 'Run by you' : 'On schedule'}</Badge>
		{#if occurrence.revision !== current}<Badge tone="outline">Revision {occurrence.revision}</Badge>{/if}
	</div>
	<time datetime={new Date(occurrence.startedAt).toISOString()}>{when(occurrence.startedAt, zone)}</time>
	{#if late && occurrence.outcome !== 'missed'}<span>Due {when(occurrence.dueAt!, zone)}</span>{/if}
	{#if detail}<span>{detail}</span>{/if}
	{#each redirected as { to }}<span>First meant for {placeName(to!)}.</span>{/each}
	{#each errors as error}<span class="error">{error}</span>{/each}
	{#if evidence}
		<span>{call?.name} answered:</span>
		<Source label="Answer from {call?.name}" code={evidence} path="answer.txt" />
	{/if}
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
	.missed,
	.blocked {
		color: var(--status-waiting);
	}

	.failed,
	.error {
		color: var(--ansi-1);
	}
</style>
