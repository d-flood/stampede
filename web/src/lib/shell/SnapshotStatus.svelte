<script lang="ts">
	import type { Device } from '#lib/device.svelte.ts';
	import { protection, reasons, type Protection } from '#lib/snapshots.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import ShieldCheck from '~icons/ph/shield-check';
	import ShieldSlash from '~icons/ph/shield-slash';
	import ShieldWarning from '~icons/ph/shield-warning';

	let { projectId, device }: { projectId: string; device: Device } = $props();
	let status = $state.raw<Protection>();
	let open = $state(false);
	let changes = $state(0);
	let limit = $state(50);
	let failed = $state(false);
	const error = $derived(failed ? 'Could not load Snapshot status.' : status?.error);
	const label = $derived(error ? 'Snapshot unavailable' : status?.skipped ? `Snapshot skipped ${files(status.skipped)}` : 'Snapshot status');

	function files(count: number) {
		return `${count.toLocaleString()} file${count === 1 ? '' : 's'}`;
	}

	$effect(() => device.listen({
		message(message) {
			if (message.type === 'hello' || (message.type === 'snapshots.changed' && message.projectId === projectId)) changes++;
		}
	}));

	$effect(() => {
		void changes;
		let current = true;
		protection(projectId, open).then((result) => {
			if (!current) return;
			status = result;
			failed = false;
		}, () => {
			if (current) failed = true;
		});
		return () => (current = false);
	});
</script>

{#if status?.at || error}
	<IconButton {label} title={label} aria-haspopup="dialog" onclick={() => { limit = 50; open = true; }}>
		{#if error}<ShieldSlash color="var(--ansi-1)" />{:else if status?.skipped}<ShieldWarning color="var(--status-waiting)" />{:else}<ShieldCheck />{/if}
	</IconButton>
{/if}

<Dialog bind:open title="Project Snapshots" closeButton={false}>
	{#if error}
		<InlineWarning role="alert">{error}</InlineWarning>
	{:else if status?.at}
		<p class="time">Last Snapshot · {new Date(status.at).toLocaleString()}</p>
		<p>
			{#if status.copied || !status.git}{files(status.copied)} saved by Stampede{/if}
			{#if status.copied && status.git}{' · '}{/if}
			{#if status.git}{files(status.git)} in Git{/if}
		</p>
		{#if status.skipped}
			<InlineWarning>{files(status.skipped)} skipped. Restore leaves these files alone.</InlineWarning>
			{#if status.files.length}
				<ul aria-label="Skipped files">
					{#each status.files.slice(0, limit) as file (file.path)}
						<li><span>{file.path}</span><span>{reasons[file.reason]}</span></li>
					{/each}
				</ul>
				{#if status.files.length > limit}<Button onclick={() => (limit += 50)}>Show more</Button>{/if}
			{:else}
				<Loading label="Loading skipped files…" />
			{/if}
		{:else}
			<p>All eligible files covered.</p>
		{/if}
	{/if}
	{#snippet actions()}
		<Button onclick={() => (open = false)}>Close</Button>
	{/snippet}
</Dialog>

<style>
	p {
		margin: 0 0 var(--space-3);
	}

	.time {
		color: var(--muted-fg);
	}

	ul {
		max-height: 50dvh;
		margin: var(--space-3) 0;
		overflow: auto;
		padding: 0;
		list-style: none;
	}

	li {
		display: flex;
		justify-content: space-between;
		gap: var(--space-3);
		padding: var(--space-2) 0;
		border-top: var(--border-width) solid var(--border);
		overflow-wrap: anywhere;
	}

	li span:last-child {
		flex: none;
		max-width: 45%;
		color: var(--muted-fg);
		text-align: right;
	}
</style>
