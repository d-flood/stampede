<script lang="ts">
	import { create, RequestError } from '#lib/files.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import TextField from '#lib/ui/TextField.svelte';

	type Kind = 'file' | 'directory' | 'document';

	let { oncreate }: { oncreate(projectId: string, parent: string, path: string, kind: Kind): void } = $props();

	const id = $props.id();
	let destination = $state({ projectId: '', path: '', kind: 'file' as Kind });
	let naming = $state(false);
	let name = $state('');
	let creating = $state(false);
	let createError = $state('');

	export function start(projectId: string, path: string, kind: Kind) {
		if (creating) return;
		destination = { projectId, path, kind };
		name = '';
		createError = '';
		naming = true;
	}

	async function createEntry(event: SubmitEvent) {
		event.preventDefault();
		if (!name.trim() || creating) return;
		const { projectId, path: parent, kind } = destination;
		const title = name.trim();
		const file = kind === 'document' && !/\.(md|markdown)$/i.test(title) ? title + '.md' : title;
		const path = parent ? parent + '/' + file : file;
		creating = true;
		try {
			await create(projectId, path, kind === 'directory');
			naming = false;
			oncreate(projectId, parent, path, kind);
		} catch (cause) {
			createError = cause instanceof RequestError && cause.status === 409
				? 'A file or directory with that name already exists.'
				: cause instanceof Error ? cause.message : String(cause);
		} finally {
			creating = false;
		}
	}
</script>

<Dialog
	bind:open={naming}
	title={destination.kind === 'document' ? 'New document' : destination.kind === 'directory' ? 'New Directory' : 'New File'}
	description={`Create in ${destination.path || 'Project root'}`}
>
	<form id="{id}-form" onsubmit={createEntry}>
		<label for="{id}-name">Name</label>
		<TextField id="{id}-name" bind:value={name} required pattern="[^/]+" autocomplete="off" spellcheck="false" disabled={creating} />
		{#if createError}<p role="alert">{createError}</p>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={creating} onclick={() => (naming = false)}>Cancel</Button>
		<Button type="submit" form="{id}-form" variant="primary" disabled={creating || !name.trim()}>{creating ? 'Creating…' : 'Create'}</Button>
	{/snippet}
</Dialog>

<style>
	label {
		display: block;
		margin-bottom: var(--space-2);
		font-weight: 500;
	}
</style>
