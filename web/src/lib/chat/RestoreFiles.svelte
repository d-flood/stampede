<script lang="ts">
	import type { Item } from '#lib/device.svelte.ts';
	import { plan, restore, type Plan, type Reason } from '#lib/snapshots.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import Loading from '#lib/ui/Loading.svelte';

	let { projectId, items }: { projectId: string; items: Item[] } = $props();

	let open = $state(false);
	let target = $state.raw<{ index: number; snapshot: number }>();
	let planned = $state.raw<Plan>();
	let restoring = $state(false);
	let error = $state('');

	const reasons: Record<Reason, string> = { 'too-large': 'Larger than 50 MB', 'online-only': 'Online-only' };
	const messages = $derived(items.flatMap((item, index) => (item.kind === 'user' ? [{ item, index }] : [])));
	const number = $derived(messages.findIndex(({ index }) => index === target?.index) + 1);
	const message = $derived(messages[number - 1]?.item);
	const changing = $derived(planned ? planned.restore.length + planned.delete.length : 0);
	const groups = $derived(
		planned
			? [
					{ label: 'Put back', detail: `As they were before message ${number}.`, files: planned.restore.map((path) => ({ path, note: '' })) },
					{ label: 'Delete', detail: `They didn't exist before message ${number}.`, files: planned.delete.map((path) => ({ path, note: '' })) },
					{ label: 'Leave alone', detail: 'Snapshots hold no copy of them.', files: planned.keep.map(({ path, reason }) => ({ path, note: reasons[reason] })) }
				].filter(({ files }) => files.length)
			: []
	);

	const files = (count: number) => `${count} file${count === 1 ? '' : 's'}`;

	export async function start(index: number, snapshot: number) {
		const asked = { index, snapshot };
		target = asked;
		planned = undefined;
		error = '';
		open = true;
		try {
			const found = await plan(projectId, snapshot);
			if (target === asked) planned = found;
		} catch (cause) {
			if (target === asked) error = cause instanceof Error ? cause.message : String(cause);
		}
	}

	async function confirm() {
		if (!target || restoring) return;
		restoring = true;
		error = '';
		try {
			await restore(projectId, target.snapshot);
			open = false;
		} catch (cause) {
			error = cause instanceof Error ? cause.message : String(cause);
		} finally {
			restoring = false;
		}
	}
</script>

<Dialog bind:open title={number ? `Restore files to before message ${number}?` : 'Restore files'}>
	{#if message}
		<blockquote><span>Before message {number}</span>{message.text || `${message.images} attached images`}</blockquote>
	{/if}
	{#if planned}
		<p class="summary">
			<strong>{changing ? `${files(changing)} will change.` : `Every recorded file already matches its state before message ${number}.`}</strong>
			{groups.map(({ label, files }) => `${label} ${files.length}`).join(' · ')}
		</p>
		{#if groups.length}
			<div class="files" role="region" aria-label="Files">
				{#each groups as group (group.label)}
					<section aria-label={group.label}>
						<h3>{group.label} <span>· {group.files.length}</span></h3>
						<p>{group.detail}</p>
						<ul>
							{#each group.files as file (file.path)}
								<li><span class="path">{file.path}</span>{#if file.note}<span class="note">{file.note}</span>{/if}</li>
							{/each}
						</ul>
					</section>
				{/each}
			</div>
		{/if}
		<p>The conversation is not rewound.</p>
	{:else if !error}
		<Loading label="Checking files…" />
	{/if}
	{#if error}<p role="alert">{error}</p>{/if}
	{#snippet actions()}
		<Button onclick={() => (open = false)}>Cancel</Button>
		<Button variant="danger" disabled={!changing} busy={restoring} onclick={confirm}>Restore files</Button>
	{/snippet}
</Dialog>

<style>
	p { margin: 0 0 var(--space-3); color: var(--muted-fg); }
	.summary strong { display: block; color: var(--color-fg); }
	blockquote { max-height: 9rem; margin: 0 0 var(--space-4); padding: var(--space-3); overflow-y: auto; border-left: 2px solid var(--ansi-1); background: var(--surface-2); white-space: pre-wrap; overflow-wrap: anywhere; }
	blockquote span { display: block; margin-bottom: var(--space-1); color: var(--muted-fg); font-size: var(--font-size-sm); }
	.files { max-height: 40dvh; margin: 0 0 var(--space-3); overflow-y: auto; border-block: var(--border-width) solid var(--border); }
	section + section { margin-top: var(--space-2); }
	h3 { position: sticky; top: 0; margin: 0; padding: var(--space-2) 0 var(--space-1); background: var(--surface-1); font-size: inherit; font-weight: 600; }
	h3 span { color: var(--muted-fg); font-weight: normal; }
	section p { margin-bottom: var(--space-1); font-size: var(--font-size-sm); }
	ul { margin: 0; padding: 0 0 var(--space-2); list-style: none; }
	li { display: flex; gap: var(--space-2); justify-content: space-between; padding: var(--space-1) 0; font-size: var(--font-size-sm); }
	.path { min-width: 0; overflow-wrap: anywhere; }
	.note { flex: none; color: var(--muted-fg); }
	p[role='alert'] { color: var(--ansi-1); }
</style>
