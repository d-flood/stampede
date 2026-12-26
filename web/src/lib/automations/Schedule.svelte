<script lang="ts">
	import type { Automation, Day, Schedule } from '#lib/automations.svelte.ts';
	import { days, lateness, repeats, span, type Draft } from '#lib/automations/schedule.ts';
	import Upcoming from '#lib/automations/Upcoming.svelte';
	import { isDark } from '#lib/scheme.svelte.ts';
	import Chip from '#lib/ui/Chip.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import Select from '#lib/ui/Select.svelte';
	import TextField from '#lib/ui/TextField.svelte';

	/** Edits when an Automation acts and how late it still may. `schedule` is what the draft asks the Host for. */
	let { automation, draft = $bindable(), schedule, label }: { automation: Automation; draft: Draft; schedule: Schedule; /** What the time of one that happens once is called. */ label: string } = $props();

	const id = $props.id();
	const { trigger } = $derived(automation);
	const late = $derived(lateness(automation, draft));
	const kinds: { value: Draft['kind']; label: string }[] = [{ value: 'once', label: 'Once' }, { value: 'weekly', label: 'On days' }, { value: 'interval', label: 'Every so often' }];
	const all = Object.keys(days) as Day[];

	const toggle = (day: Day) => (draft.days = all.filter((other) => (other === day) !== draft.days.includes(other)));
</script>

{#if trigger.kind === 'event'}
	<p>{repeats(trigger)}. To change what it waits for, ask a Chat.</p>
{:else}
	<Segmented aria-label="Repeats" options={kinds} bind:value={draft.kind} />
	{#if draft.kind === 'once'}
		<label for="{id}-at">{label} in {trigger.zone}</label>
		<TextField id="{id}-at" type="datetime-local" style="color-scheme: {isDark() ? 'dark' : 'light'}" bind:value={draft.at} required />
	{:else}
		{#if draft.kind === 'weekly'}
			<div class="row" role="group" aria-label="Days">
				{#each all as day (day)}<Chip pressed={draft.days.includes(day)} onclick={() => toggle(day)}>{days[day]}</Chip>{/each}
			</div>
			<label for="{id}-time">Time in {trigger.zone}</label>
			<TextField id="{id}-time" type="time" style="color-scheme: {isDark() ? 'dark' : 'light'}" bind:value={draft.time} required />
		{:else}
			<label for="{id}-every">Every</label>
			<div class="every">
				<TextField id="{id}-every" type="number" min={draft.unit === 1 ? 5 : 1} step="1" bind:value={draft.every} required />
				<Select aria-label="Unit" bind:value={draft.unit}><option value={1}>minutes</option><option value={60}>hours</option></Select>
			</div>
		{/if}
		<div class="next">
			<span>Next</span>
			<div><Upcoming {automation} {schedule} /></div>
		</div>
	{/if}
{/if}
<label for="{id}-late">If late</label>
<Select id="{id}-late" bind:value={() => late.minutes, (minutes) => (draft.late = minutes)}>
	{#each late.choices as minutes (minutes)}<option value={minutes}>{minutes ? `Still start up to ${span(minutes)} late` : 'Skip it'}</option>{/each}
</Select>

<style>
	label,
	p,
	.next > span {
		color: var(--muted-fg);
	}

	p {
		margin: 0;
	}

	.row {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1);
	}

	.every {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: var(--space-2);
	}

	.next {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: var(--space-4);
	}
</style>
