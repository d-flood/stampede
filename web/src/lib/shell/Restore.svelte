<script lang="ts">
	import { restore, snapshots, type Snapshot } from '#lib/snapshots.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import Loading from '#lib/ui/Loading.svelte';

	type Props = { projectId: string; onrestore(): void };

	let { projectId, onrestore }: Props = $props();

	let open = $state(false);
	let path = $state('');
	let listed = $state.raw<Snapshot[]>();
	let restoring = $state<number>();
	let error = $state('');

	const time = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
	const day = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
	const full = new Intl.DateTimeFormat(undefined, { dateStyle: 'full', timeStyle: 'medium' });
	const skipped = { 'too-large': 'Too large to keep', 'online-only': 'Online-only, not kept' };

	export async function start(target: string) {
		path = target;
		listed = undefined;
		error = '';
		open = true;
		try {
			const found = await snapshots(projectId, target);
			if (path === target) listed = found;
		} catch (cause) {
			if (path !== target) return;
			listed = [];
			error = cause instanceof Error ? cause.message : String(cause);
		}
	}

	function when(at: number) {
		const date = new Date(at);
		return (date.toDateString() === new Date().toDateString() ? time : day).format(date);
	}

	function detail(snapshot: Snapshot) {
		const phase = snapshot.chat === null ? undefined : snapshot.phase === 'before' ? 'Before the turn' : 'After the turn';
		const state = snapshot.reason ? skipped[snapshot.reason] : snapshot.state === 'deleted' ? 'Not present' : undefined;
		return [phase, state].filter(Boolean).join(' · ');
	}

	async function choose(snapshot: Snapshot) {
		if (restoring !== undefined) return;
		restoring = snapshot.id;
		error = '';
		try {
			await restore(projectId, snapshot.id, path);
			onrestore();
			open = false;
		} catch (cause) {
			error = cause instanceof Error ? cause.message : String(cause);
		} finally {
			restoring = undefined;
		}
	}
</script>

<Dialog bind:open title="Restore File" description={`Restore “${path}” as it was in a Snapshot.`}>
	{#if !listed}
		<Loading label="Loading Snapshots…" />
	{:else if listed.length}
		<ol>
			{#each listed as snapshot (snapshot.id)}
				<li>
					<div class="about">
						<span class="title">{snapshot.chat === null ? (snapshot.phase === 'before' ? 'Before a restore' : 'After a restore') : snapshot.title}</span>
						<span class="detail">
							<time datetime={new Date(snapshot.at).toISOString()} title={full.format(snapshot.at)}>{when(snapshot.at)}</time>
							{#if detail(snapshot)}· {detail(snapshot)}{/if}
						</span>
					</div>
					<Button size="sm" disabled={snapshot.state === 'skipped' || restoring !== undefined} busy={restoring === snapshot.id} onclick={() => choose(snapshot)}>Restore</Button>
				</li>
			{/each}
		</ol>
	{:else if !error}
		<p>No Snapshot holds this file yet. Stampede records one before and after every Agent turn.</p>
	{/if}
	{#if error}<p role="alert">{error}</p>{/if}
	{#snippet actions()}
		<Button onclick={() => (open = false)}>Close</Button>
	{/snippet}
</Dialog>

<style>
	ol {
		display: flex;
		flex-direction: column;
		max-height: 55dvh;
		margin: 0;
		padding: 0;
		overflow-y: auto;
		list-style: none;
	}

	li {
		display: flex;
		align-items: center;
		gap: var(--space-4);
		padding: var(--space-2) 0;
	}

	li + li {
		border-top: var(--border-width) solid var(--border);
	}

	.about {
		display: flex;
		flex: 1;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
	}

	.title {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.detail,
	p {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	p {
		margin: 0;
	}

	p[role='alert'] {
		margin-top: var(--space-3);
		color: var(--ansi-1);
	}
</style>
