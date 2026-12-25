<script lang="ts">
	import { duration } from '#lib/chat/agents.ts';
	import Code from '#lib/chat/Code.svelte';
	import { live, outcome, progress } from '#lib/chat/compute.ts';
	import Elapsed from '#lib/chat/Elapsed.svelte';
	import type { ComputeJob } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import Button from '#lib/ui/Button.svelte';
	import Chip from '#lib/ui/Chip.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import Popover from '#lib/ui/Popover.svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import Cpu from '~icons/ph/cpu';

	let { jobs, oncancel, onresolve }: { jobs: ComputeJob[]; oncancel(id: string): void; onresolve?(id: string): void } = $props();

	let open = $state(false);
	const cancelled = new SvelteSet<string>();
	const resolved = new SvelteSet<string>();
	const active = $derived(jobs.filter(live));
	const finished = $derived(jobs.filter((job) => !live(job)).reverse());
	const running = $derived(active.filter(({ phase }) => phase !== 'queued').length);
	const uncertain = $derived(finished.filter(({ phase }) => phase === 'uncertain').length);
	const summary = $derived(
		[
			[running, 'running'],
			[active.length - running, 'queued'],
			[uncertain, 'uncertain'],
			[finished.length - uncertain, 'done']
		]
			.filter(([count]) => count)
			.map(([count, label]) => `${count} ${label}`)
			.join(', ')
	);

	function cancel(id: string) {
		cancelled.add(id);
		oncancel(id);
	}

	function resolve(id: string) {
		resolved.add(id);
		onresolve?.(id);
	}
</script>

{#snippet row(job: ComputeJob)}
	<li class="job">
		<div class="line">
			<span class="command"><Code code={job.command} path="command.sh" /></span>
			{#if live(job)}
				<Elapsed startedAt={job.startedAt ?? job.submittedAt} />
				<Button size="sm" variant="ghost" disabled={cancelled.has(job.id)} onclick={() => cancel(job.id)}>Cancel</Button>
			{:else if job.phase === 'uncertain' && onresolve}
				<Button size="sm" variant="ghost" disabled={resolved.has(job.id)} onclick={() => resolve(job.id)}>Mark stopped</Button>
			{:else if job.endedAt !== undefined}
				<span class="took">{duration(job.endedAt - (job.startedAt ?? job.submittedAt))}</span>
			{/if}
		</div>
		<span class={['state', job.phase, { nonzero: !!job.exitCode, incomplete: job.phase === 'completed' && !!job.reason }]}>{live(job) ? progress(job) : outcome(job)}</span>
	</li>
{/snippet}

{#snippet list()}
	{#if active.length}
		<strong>Active</strong>
		<ul>{#each active as job (job.id)}{@render row(job)}{/each}</ul>
	{/if}
	{#if finished.length}
		<strong class="finished">Finished</strong>
		<ul>{#each finished as job (job.id)}{@render row(job)}{/each}</ul>
	{/if}
{/snippet}

{#snippet chip(props: Record<string, unknown>)}
	<Chip {...props} variant="ghost" aria-label={`Compute: ${summary}`}>
		<span class="icon" class:running={running > 0}><Cpu /></span><span>{form() === 'phone' ? summary : `Compute · ${summary}`}</span>
	</Chip>
{/snippet}

<section class="tray-compute" aria-label="Compute">
	{#if form() === 'phone'}
		{@render chip({ onclick: () => (open = true) })}
		<Dialog bind:open full title="Compute">
			<section aria-label="Compute jobs">{@render list()}</section>
		</Dialog>
	{:else}
		<Popover bind:open label="Compute" side="top" width="32rem" trigger={chip}>
			<section class="jobs" aria-label="Compute jobs">{@render list()}</section>
		</Popover>
	{/if}
</section>

<style>
	.tray-compute { display: flex; flex: none; min-width: 0; }
	.icon { display: inline-flex; }
	.icon.running :global(svg) { color: var(--status-working); }
	.jobs { max-height: 40vh; overflow: auto; }
	strong { display: block; font-size: var(--font-size-sm); font-weight: 600; }
	.finished { margin-top: var(--space-3); color: var(--muted-fg); }
	ul { margin: 0; padding: 0; list-style: none; }
	.job { display: grid; min-width: 0; padding-block: var(--space-1); }
	.line { display: flex; align-items: center; gap: var(--space-2); min-width: 0; min-height: var(--target-min); }
	.command { flex: 1; min-width: 0; overflow: hidden; font-family: var(--font-mono); font-size: var(--font-size-sm); text-overflow: ellipsis; white-space: nowrap; }
	.took { flex: none; color: var(--muted-fg); font-variant-numeric: tabular-nums; }
	.state { min-width: 0; color: var(--muted-fg); font-size: var(--font-size-sm); overflow-wrap: anywhere; }
	.state:is(.running, .preparing, .collecting) { color: var(--status-working); }
	.state:is(.failed, .uncertain, .nonzero) { color: var(--ansi-1); }
	.state.completed:not(.nonzero) { color: var(--status-done); }
	.state.incomplete:not(.nonzero) { color: var(--status-waiting); }
</style>
