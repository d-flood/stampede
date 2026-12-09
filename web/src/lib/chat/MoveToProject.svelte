<script lang="ts" module>
	import type { Chat, Device, Project } from '#lib/device.svelte.ts';

	export function canMove(chat: Chat | undefined, device: Device) {
		return device.connection === 'connected' && chat?.status === 'done' && !chat.dormant && !chat.closing && !chat.queued.length;
	}
</script>

<script lang="ts">
	import { labels } from '#lib/projects.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import { onMount } from 'svelte';
	import FolderSimple from '~icons/ph/folder-simple';
	import Check from '~icons/ph/check';

	let { device, chatId, chat, projects, onclose }: { device: Device; chatId: string; chat?: Chat; projects: Project[]; onclose(): void } = $props();
	let selected = $state('');
	let moving = $state(false);
	let error = $state('');
	const names = $derived(labels(projects));
	const ready = $derived(!moving && canMove(chat, device) && projects.some(({ id }) => id === selected));

	onMount(() => device.listen({ message(message) {
		if (message.type === 'chat.move.error' && message.chatId === chatId) {
			moving = false;
			error = message.error;
		} else if (message.type === 'hello') {
			moving = false;
		}
	} }));

	function move() {
		if (!ready) return;
		error = '';
		moving = true;
		device.send({ type: 'chat.move.project', chatId, projectId: selected });
	}
</script>

<Dialog bind:open={() => true, (open) => { if (!open) onclose(); }} title="Move to Project" description="Choose a Project for this Chat and its files." dismissible={!moving}>
	<div class="projects" role="group" aria-label="Open Projects">
		{#each projects as project, i (project.id)}
			<ListItem element="button" size="md" aria-pressed={selected === project.id} data-selected={selected === project.id || undefined}
				data-autofocus={i === 0 || undefined} disabled={moving} onclick={() => { selected = project.id; error = ''; }}>
				<FolderSimple aria-hidden="true" />
				<span class="project"><strong>{names.get(project.id)}</strong><span class="path">{project.path}</span></span>
				{#if selected === project.id}<Check aria-hidden="true" />{/if}
			</ListItem>
		{:else}
			<p>No open Projects on this Host.</p>
		{/each}
	</div>
	{#if moving}<p role="status">Moving Chat…</p>{/if}
	{#if error}<p role="alert">{error}</p>{/if}
	{#snippet actions()}
		<Button disabled={moving} onclick={onclose}>Cancel</Button>
		<Button variant="primary" disabled={!ready} onclick={move}>Move</Button>
	{/snippet}
</Dialog>

<style>
	.projects { max-height: 45dvh; overflow: auto; }
	.project { flex: 1; min-width: 0; display: grid; gap: var(--space-1); overflow-wrap: anywhere; }
	.path { color: var(--muted-fg); font-size: var(--font-size-sm); }
	p { margin: var(--space-2) 0 0; color: var(--muted-fg); overflow-wrap: anywhere; }
	[role='alert'] { color: var(--ansi-1); }
</style>
