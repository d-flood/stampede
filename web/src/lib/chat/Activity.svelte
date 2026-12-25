<script lang="ts">
	import { activityLabel } from '#lib/chat/stampede-tools.ts';
	import { brief } from '#lib/chat/brief.ts';
	import { live, progress } from '#lib/chat/compute.ts';
	import Elapsed from '#lib/chat/Elapsed.svelte';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { waits } from '#lib/chat/shells.ts';
	import type { ComputeJob, Status } from '#lib/device.svelte.ts';
	import { BackgroundMark, WaitingMark, WorkingMark } from '#lib/ui/spinners.ts';
	import { fade } from 'svelte/transition';
	import CheckBold from '~icons/ph/check-bold';

	let { status, activity, shell, compute, composer = false }: {
		status: Status;
		activity?: string | null;
		shell?: string;
		/** The Chat's latest Compute job, which its turn waits on while it is live. */
		compute?: ComputeJob;
		composer?: boolean;
	} = $props();

	const background = $derived(status === 'done' ? !!shell : status === 'working' && waits(activity));
	const job = $derived(status === 'working' && compute && live(compute) ? compute : undefined);
	const label = $derived(status === 'waiting' ? 'Waiting for your reply' : background && shell ? `Running ${shell}` : job ? progress(job, 'Compute') : activityLabel(activity || 'Working…'));

	function finish(_: Element) {
		return {
			duration: status === 'done' && !background ? 1400 : 0,
			css: (_: number, u: number) => `visibility: visible; opacity: ${Math.min(1, u * 7, (1 - u) * 2.5)}`
		};
	}
</script>

{#if status !== 'done' || background}
	<div class="activity" class:composer class:waiting={status === 'waiting'} class:background>
		<div class="live" role="status" aria-label="Current activity" out:fade={{ duration: 150 }}>
			{#if status === 'waiting'}
				<WaitingMark />
			{:else if background}
				<BackgroundMark />
			{:else}
				<WorkingMark wide={composer} />
			{/if}
			<span class="label">{composer ? brief(label, hostInfo()) : label}</span>
			{#if job}<Elapsed startedAt={job.startedAt ?? job.submittedAt} />{/if}
			{#if background}<span class="after">· Agent waiting</span>{/if}
		</div>
		{#if composer}
			<span class="done" aria-hidden="true" out:finish|global><CheckBold /> Done</span>
		{/if}
	</div>
{/if}

<style>
	.activity {
		display: grid;
		flex: none;
		min-width: 0;
		min-height: var(--target-min);
		color: var(--status-working);
		font-size: var(--font-size-sm);
	}

	.composer { padding-inline: var(--space-4); font-weight: 550; }
	.waiting { color: var(--status-waiting); }
	.background { color: var(--status-background); }

	.live, .done {
		grid-area: 1 / 1;
		display: flex;
		align-items: center;
		gap: var(--space-2);
		min-width: 0;
		white-space: nowrap;
	}

	.label { overflow: hidden; text-overflow: ellipsis; }
	.after { color: var(--muted-fg); font-weight: 400; }
	.done { visibility: hidden; color: var(--status-done); }
</style>
