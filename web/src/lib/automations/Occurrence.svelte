<script lang="ts">
	import { placeName, when, type Call, type Occurrence } from '#lib/automations.svelte.ts';
	import Text from '#lib/chat/Text.svelte';
	import Source from '#lib/integrations/Source.svelte';
	import Badge from '#lib/ui/Badge.svelte';

	let { occurrence, zone, current, calls = false }: { occurrence: Occurrence; zone: string; /** The revision the Automation is on now. */ current: number; /** Whether the Automation does more than send a message. */ calls?: boolean } = $props();

	const last = (role: Call['role']) => occurrence.steps.findLast(({ step }) => step.kind === 'call' && step.role === role);

	const causes = { manual: 'Run by you', scheduled: 'On schedule', event: 'On an event' };
	const outcomes = { running: 'Sending…', succeeded: 'Sent', failed: 'Failed', uncertain: 'May not have arrived', missed: 'Not sent', blocked: 'Not sent', redirected: 'Redirected' };
	const delivered = { ...outcomes, running: 'Delivering…', succeeded: 'Delivered', failed: 'Not delivered' };
	const called = { ...outcomes, running: 'Under way…', succeeded: 'Done', uncertain: 'May have happened', missed: 'Not done', blocked: 'Not done' };
	const step = $derived(occurrence.steps[0]?.step);
	const call = $derived(step?.kind === 'call' ? step : undefined);
	const logic = $derived(step?.kind === 'logic');
	const program = $derived(step?.kind === 'program');
	const analysis = $derived(step?.kind === 'analysis');
	const prompt = $derived(step?.kind === 'prompt' ? step : undefined);
	const works = $derived(!!call || logic || program);
	const warning = $derived(!!call?.role);
	/** The tools its logic was let use. */
	const used = $derived(logic ? occurrence.steps.flatMap(({ step, outcome }) => (step.kind === 'call' && !step.role ? { step, outcome } : [])) : []);
	const warn = $derived(last('warn'));
	const signOut = $derived(last('sign_out'));
	const answers = $derived(occurrence.steps.filter(({ evidence }) => evidence));
	const told = $derived(logic ? occurrence.steps[0].evidence : undefined);
	const evidence = $derived(warning || logic ? answers.flatMap(({ step, evidence }) => (step.kind === 'call' ? `${step.tool}: ${evidence}` : [])).join('\n') : answers[0]?.evidence);
	const source = $derived(program ? 'It printed:' : logic ? 'Its tools answered:' : `${call?.name} answered:`);
	const pushes = $derived(occurrence.deliveries.filter(({ to }) => !to));
	const report = $derived(occurrence.deliveries.find(({ to, outcome }) => to && outcome !== 'redirected'));
	const outcome = $derived((!works && !prompt && report?.outcome) || occurrence.outcome);
	const headline = $derived.by(() => {
		if (occurrence.gap) return 'May have missed one';
		if (outcome !== 'succeeded' && used.some(({ outcome }) => outcome === 'succeeded') && outcome !== 'running' && outcome !== 'uncertain') return 'Stopped partway';
		if (analysis && !report) return { ...called, succeeded: occurrence.window?.count ? 'Done' : 'Nothing new', uncertain: 'Interrupted' }[outcome];
		if (analysis) return delivered[outcome];
		if (prompt) return outcomes[outcome];
		if (!warning || outcome === 'running') return (calls ? called : report ? delivered : outcomes)[outcome];
		if (!signOut) return { ...called, succeeded: 'Warned', uncertain: 'May have been warned' }[outcome];
		return signOut.outcome === 'succeeded' ? 'Signed out' : signOut.outcome === 'uncertain' ? 'May have been signed out' : 'Not signed out';
	});
	const reached = $derived(pushes.filter(({ outcome }) => outcome === 'succeeded').length);
	const redirected = $derived(occurrence.deliveries.filter(({ outcome }) => outcome === 'redirected'));
	const errors = $derived([...new Set([...occurrence.steps, ...occurrence.deliveries.filter(({ outcome }) => outcome !== 'redirected')].flatMap(({ error }) => error ?? []))]);
	const late = $derived(occurrence.dueAt !== undefined && occurrence.startedAt - occurrence.dueAt >= 60_000);
	const others = $derived.by(() => {
		const one = occurrence.skipped === 1;
		return occurrence.event ? `${occurrence.skipped} other ${one ? 'event' : 'events'} started nothing of ${one ? 'its' : 'their'} own.` : `${occurrence.skipped} earlier ${one ? 'time was' : 'times were'} skipped.`;
	});
	/** What came of the warning, and what is left of it to do. */
	const warned = $derived.by(() => {
		if (!warn) return '';
		if (warn.confirmedAt !== undefined) return `The warning was on screen by ${when(warn.confirmedAt, zone)}.`;
		if (warn.outcome === 'running') return 'Giving the warning.';
		return warn.outcome === 'uncertain' ? 'The warning may have been shown.' : 'No warning was shown.';
	});
	const leaves = $derived.by(() => {
		if (occurrence.nextAt !== undefined) return `Signs out at ${when(occurrence.nextAt, zone)}, if it’s still the same sign-in.`;
		if (signOut?.confirmedAt !== undefined) return `Signed out by ${when(signOut.confirmedAt, zone)}.`;
		return outcome === 'missed' && !errors.length ? 'The Host was off, paused or busy until it was too late.' : '';
	});
	const answered = $derived.by(() => {
		if (!report) return '';
		const place = placeName(report.to!);
		return report.outcome === 'succeeded' ? `Its answer was left in ${place}.` : report.outcome === 'running' ? `Leaving its answer in ${place}.` : `Its answer didn’t reach ${place}.`;
	});
	const looked = $derived.by(() => {
		if (!occurrence.window) return outcome === 'running' ? 'Looking for what changed.' : '';
		const { from, until, count } = occurrence.window;
		const span = `from ${when(from, zone)} to ${when(until, zone)}`;
		if (!count) return `Nothing changed ${span}, so no Agent ran.`;
		return `${count} ${count === 1 ? 'conversation' : 'conversations'} changed ${span}.${occurrence.outcome === 'running' ? ' A new Chat is writing the report.' : ''}`;
	});
	const detail = $derived.by(() => {
		if (occurrence.gap) return '';
		const browsers = `${pushes.length} ${pushes.length === 1 ? 'browser' : 'browsers'}`;
		if (works) {
			const pushed = pushes.length ? `Notified ${reached} of ${browsers}.` : '';
			if (warning) return [warned, leaves, answered, pushed].filter(Boolean).join(' ');
			if (outcome === 'running') return logic ? 'Deciding what to do.' : program ? 'Running the program.' : `Using ${call!.name}.`;
			if (outcome === 'missed') return 'The Host was off, paused or busy until it was too late.';
			if (logic) {
				const did = used.length ? `Used ${used.map(({ step }) => `${step.tool} of ${step.name}`).join(', ')}.` : outcome === 'succeeded' && !told ? 'It had nothing to do or tell you.' : 'It used none of its tools.';
				return [did, told && answered, pushed].filter(Boolean).join(' ');
			}
			if (outcome === 'blocked') return `${program ? 'The program wasn’t started.' : `Nothing was sent to ${call!.name}.`} ${pushed}`;
			return `${answered} ${pushed}`.trim();
		}
		if (prompt) return `${outcome === 'succeeded' ? 'Sent to' : 'Meant for'} ${placeName(prompt.to)}.`;
		if (report) {
			const place = placeName(report.to!);
			const tried = report.attempt > 1 ? ` Tried ${report.attempt} times.` : '';
			const pushed = pushes.length ? ` Notified ${reached} of ${browsers}.` : '';
			if (outcome === 'succeeded') return `Left in ${place}.${pushed}`;
			return outcome === 'running' ? `Leaving it in ${place}.` : `Meant for ${place}.${tried}${pushed}`;
		}
		if (outcome === 'missed') return `The Host was off, paused or busy until it was too late${calls ? '' : ' to send'}.`;
		if (analysis && !pushes.length) return '';
		if (!pushes.length) return 'Shown in Stampede. No browser has notifications on.';
		if (outcome === 'running') return `Notifying ${browsers}.`;
		return `Reached ${reached} of ${browsers}.`;
	});
</script>

<div class="occurrence">
	<div class="line">
		<strong class={outcome}>{headline}</strong>
		<Badge tone="outline">{causes[occurrence.cause]}</Badge>
		{#if program}<Badge tone="outline">Host program</Badge>{:else if analysis && occurrence.window?.count}<Badge tone="outline">New Chat</Badge>{:else if prompt}<Badge tone="outline">Message to an Agent</Badge>{/if}
		{#if occurrence.revision !== current}<Badge tone="outline">Revision {occurrence.revision}</Badge>{/if}
	</div>
	<time datetime={new Date(occurrence.startedAt).toISOString()}>{when(occurrence.startedAt, zone)}</time>
	{#if occurrence.event}<span>{occurrence.event}</span>{/if}
	{#if late}<span>{occurrence.event ? 'Happened' : 'Due'} {when(occurrence.dueAt!, zone)}</span>{/if}
	{#if analysis && looked}<span>{looked}</span>{/if}
	{#each occurrence.window?.gaps ?? [] as gap (gap)}<span>{gap}</span>{/each}
	{#if detail}<span>{detail}</span>{/if}
	{#if prompt && occurrence.revision !== current}<p>{prompt.text}</p>{/if}
	{#if occurrence.skipped}<span>{others}</span>{/if}
	{#each redirected as { to }}<span>First meant for {placeName(to!)}.</span>{/each}
	{#each errors as error}<span class="error">{error}</span>{/each}
	{#if told}<p>{told}</p>{/if}
	{#if analysis}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex (A scrolling region needs keyboard access.) -->
		{#if evidence && report?.outcome !== 'succeeded'}<div class="written" role="region" aria-label="What its Agent wrote" tabindex="0"><Text item={{ kind: 'text', text: evidence, streaming: false, phase: 'final' }} unattended /></div>{/if}
	{:else if evidence}
		<span>{source}</span>
		<Source label={call ? `Answer from ${call.name}` : program ? 'What it printed' : 'Answers of its tools'} code={evidence} path="answer.txt" />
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

	p {
		margin: 0;
		color: var(--color-fg);
		white-space: pre-wrap;
	}

	.written {
		max-height: 50vh;
		overflow: auto;
		color: var(--color-fg);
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
