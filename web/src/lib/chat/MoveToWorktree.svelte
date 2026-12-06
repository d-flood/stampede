<script lang="ts">
	import type { Chat, Device } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import { onMount } from 'svelte';

	let { device, chat }: { device: Device; chat: Chat } = $props();
	let open = $state(false);
	let branch = $state('');
	let moveChanges = $state(true);
	let moving = $state(false);
	let error = $state('');
	const live = $derived(device.connection === 'connected');
	const ready = $derived(live && chat.status === 'done' && !chat.queued.length && !moving);

	onMount(() => device.listen({ message(message) {
		if (message.type === 'chat.move.error' && message.chatId === chat.id) {
			moving = false;
			error = message.error;
			open = true;
		} else if (message.type === 'chat.moved' && message.chatId === chat.id) {
			moving = false;
			open = false;
		} else if (message.type === 'hello') {
			moving = false;
		}
	} }));

	export function enabled() {
		return ready;
	}

	export function show() {
		branch = '';
		moveChanges = true;
		error = '';
		open = true;
	}

	function move() {
		if (!ready || !branch.trim()) return;
		error = '';
		moving = true;
		device.send({ type: 'chat.move', chatId: chat.id, branch: branch.trim(), moveChanges });
	}
</script>

<Dialog bind:open title="Move to new worktree" description="Cut a new branch from the current one and continue this Chat there.">
	<form id="move-{chat.id}" onsubmit={(event) => { event.preventDefault(); move(); }}>
		<label for="move-branch-{chat.id}">New branch</label>
		<TextField id="move-branch-{chat.id}" bind:value={branch} required autocomplete="off" autocapitalize="off" spellcheck="false" disabled={moving} {@attach (element) => element.focus()} />
		<div class="option">
			<label for="move-changes-{chat.id}">Move uncommitted changes</label>
			<Toggle id="move-changes-{chat.id}" bind:checked={moveChanges} disabled={moving} />
		</div>
		{#if moving}<p role="status">Moving {chat.rig}…</p>{/if}
		{#if error}<p role="alert">{error}</p>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={moving} onclick={() => (open = false)}>Cancel</Button>
		<Button variant="primary" type="submit" form="move-{chat.id}" disabled={!ready || !branch.trim()}>Move</Button>
	{/snippet}
</Dialog>

<style>
	form { display: flex; flex-direction: column; gap: var(--space-2); }
	.option { display: flex; align-items: center; justify-content: space-between; gap: var(--space-2); }
	label { font-weight: 600; }
	p { margin: var(--space-2) 0 0; color: var(--muted-fg); overflow-wrap: anywhere; }
	[role='alert'] { color: var(--ansi-1); }
</style>
