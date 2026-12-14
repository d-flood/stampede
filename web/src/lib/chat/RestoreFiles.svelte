<script lang="ts">
	import { reasons, type Plan } from '#lib/snapshots.ts';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';

	let { planned }: { planned: Plan } = $props();
	const changing = $derived(planned.restore.length + planned.delete.length);
	const groups = $derived([
		{ label: 'Restore', files: planned.restore.map((path) => ({ path, note: '' })) },
		{ label: 'Delete', files: planned.delete.map((path) => ({ path, note: '' })) },
		{ label: 'Skipped by Snapshots', files: planned.keep.map(({ path, reason }) => ({ path, note: reasons[reason] })) }
	].filter(({ files }) => files.length));
</script>

{#if changing}
	<p>Stampede will save a safety Snapshot before changing {changing} {changing === 1 ? 'file' : 'files'}.</p>
	<InlineWarning>This can overwrite later edits by you or other Chats in this Project.</InlineWarning>
{:else}
	<p>No recorded file changes to restore.</p>
{/if}
{#if groups.length}
	<div class="files" role="region" aria-label="Files">
		{#each groups as group (group.label)}
			<section aria-label={group.label}>
				<h3>{group.label} <span>· {group.files.length}</span></h3>
				<ul>
					{#each group.files as file (file.path)}
						<li><span class="path">{file.path}</span>{#if file.note}<span class="note">{file.note}</span>{/if}</li>
					{/each}
				</ul>
			</section>
		{/each}
	</div>
{/if}

<style>
	p { margin: 0 0 var(--space-2); }
	.files { max-height: 30dvh; margin: var(--space-2) 0 var(--space-3); overflow-y: auto; }
	section + section { margin-top: var(--space-2); }
	h3 { position: sticky; top: 0; margin: 0; padding: var(--space-2) 0 var(--space-1); background: var(--surface-1); font-size: inherit; font-weight: 600; }
	h3 span { color: var(--muted-fg); font-weight: normal; }
	ul { margin: 0; padding: 0 0 var(--space-2); list-style: none; }
	li { display: flex; gap: var(--space-2); justify-content: space-between; padding: var(--space-1) 0; font-size: var(--font-size-sm); }
	.path { min-width: 0; overflow-wrap: anywhere; }
	.note { flex: none; max-width: 45%; color: var(--muted-fg); text-align: right; }
</style>
