<script lang="ts">
	import { agentNames, rigs, runsOn } from '#lib/config.svelte.ts';
	import type { Capabilities, Chat, Device } from '#lib/device.svelte.ts';
	import { hostOf } from '#lib/host.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import Select from '#lib/ui/Select.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import { onMount } from 'svelte';

	type Mode = 'fork' | 'handoff';

	let { device, chat, capabilities, available }: { device: Device; chat: Chat; capabilities: Capabilities; available: boolean } = $props();
	let open = $state(false);
	let mode = $state<Mode>('fork');
	let rig = $state('');
	let forkRig = $state('');
	let focus = $state('');
	let draft = $state('');
	let preparing = $state(false);
	let forking = $state(false);
	let error = $state('');
	const live = $derived(device.connection === 'connected');
	const configured = $derived(rigs().filter((rig) => runsOn(hostOf(chat.projectId), rig.agent)));
	const siblings = $derived([...new Set([chat.rig, ...configured.filter(({ agent }) => agent === chat.agent).map(({ name }) => name)])]);
	const working = $derived(chat.status !== 'done');
	const unforkable = $derived(chat.agent === 'antigravity' ? 'Google Antigravity can’t fork Chats.' : capabilities.forks ? '' : 'This Chat can’t be forked.');
	const unready = $derived(chat.dormant ? 'Send a message to resume the Session before handing it off.' : working || chat.queued.length ? 'Wait for this Chat to finish before preparing a handoff.' : '');
	const canFork = $derived(live && available && !unforkable);
	const canHandoff = $derived(live && available && !unready && configured.length > 0);
	const ready = $derived(canHandoff && !preparing);
	const modes = $derived([
		{ value: 'fork' as const, label: 'Fork', disabled: !canFork, tip: unforkable || undefined },
		{ value: 'handoff' as const, label: 'Handoff', disabled: !canHandoff, tip: unready || undefined }
	]);

	onMount(() => device.listen({ message(message) {
		if (message.type === 'chat.handoff.error' && message.chatId === chat.id) {
			preparing = false;
			error = message.error;
			open = true;
		} else if (message.type === 'chat.created' && message.chat.handoffFrom === chat.id) {
			preparing = false;
			open = false;
		} else if (forking && ((message.type === 'chat.created' && message.chat.forkedFrom === chat.id) || (message.type === 'chat.fork.error' && message.chatId === chat.id))) {
			forking = false;
			open = false;
		} else if (message.type === 'hello') {
			preparing = false;
			forking = false;
		}
	} }));

	export function enabled(only?: Mode) {
		if (preparing || forking) return false;
		return only === 'fork' ? canFork : only === 'handoff' ? canHandoff : canFork || canHandoff;
	}

	export function show(options: { mode?: Mode; draft?: string; focus?: string } = {}) {
		mode = options.mode ?? (canFork ? 'fork' : 'handoff');
		rig = configured.some(({ name }) => name === chat.rig) ? chat.rig : (configured[0]?.name ?? '');
		forkRig = chat.rig;
		focus = options.focus ?? '';
		draft = options.draft ?? '';
		error = '';
		open = true;
	}

	function prepare() {
		if (!ready || !configured.some(({ name }) => name === rig)) return;
		error = '';
		preparing = true;
		device.send({ type: 'chat.handoff', chatId: chat.id, rig, focus: focus.trim() });
	}

	function fork() {
		if (!canFork || forking) return;
		forking = true;
		device.send({ type: 'chat.fork', chatId: chat.id, rig: forkRig, draft: draft || undefined });
	}
</script>

<Dialog bind:open title="New Chat from here">
	<form id="handoff-{chat.id}" onsubmit={(event) => { event.preventDefault(); if (mode === 'fork') fork(); else prepare(); }}>
		<Segmented aria-label="Mode" aria-describedby="handoff-hint-{chat.id}" options={modes} bind:value={mode} disabled={preparing || forking} />
		{#if mode === 'fork'}
			<p class="hint" id="handoff-hint-{chat.id}">Continues this conversation with its full context.{#if working}{' '}The running turn isn’t included.{/if}</p>
			<label for="handoff-rig-{chat.id}">Rig</label>
			<Select id="handoff-rig-{chat.id}" bind:value={forkRig} disabled={forking}>
				{#each siblings as name (name)}
					<option value={name}>{name} · {agentNames[chat.agent]}</option>
				{/each}
			</Select>
		{:else}
			<p class="hint" id="handoff-hint-{chat.id}">Prepare a handoff, then review and edit it in the new Chat’s Composer before sending.</p>
			<label for="handoff-rig-{chat.id}">Rig</label>
			<Select id="handoff-rig-{chat.id}" bind:value={rig} disabled={preparing}>
				{#each configured as option (option.name)}
					<option value={option.name}>{option.name} · {agentNames[option.agent]}</option>
				{/each}
			</Select>
			<label for="handoff-focus-{chat.id}">Focus <span>(optional)</span></label>
			<TextArea id="handoff-focus-{chat.id}" bind:value={focus} disabled={preparing} placeholder="What should the new Chat focus on?" rows={3} {@attach (element) => { requestAnimationFrame(() => element.focus()); }} />
			{#if preparing}<p role="status">Preparing handoff in {chat.rig}…</p>{/if}
			{#if error}<p role="alert">{error}</p>{/if}
		{/if}
	</form>
	{#snippet actions()}
		{#if preparing}
			<Button disabled={!live} onclick={() => device.send({ type: 'chat.interrupt', chatId: chat.id })}>Stop</Button>
		{:else}
			<Button onclick={() => (open = false)}>Cancel</Button>
		{/if}
		{#if mode === 'fork'}
			<Button variant="primary" type="submit" form="handoff-{chat.id}" disabled={!canFork || forking}>{forking ? 'Forking…' : 'Fork'}</Button>
		{:else}
			<Button variant="primary" type="submit" form="handoff-{chat.id}" disabled={!ready || !configured.some(({ name }) => name === rig)}>Prepare handoff</Button>
		{/if}
	{/snippet}
</Dialog>

<style>
	form { display: flex; flex-direction: column; gap: var(--space-2); }
	label { margin-top: var(--space-2); font-weight: 600; }
	span, p { color: var(--muted-fg); }
	span { font-weight: normal; }
	form > :global(.segmented) { margin-block: var(--space-1); }
	form > :global(textarea) { max-height: 30vh; }
	p { margin: var(--space-2) 0 0; }
	.hint { margin: 0 0 var(--space-1); }
	.hint + label { margin-top: 0; }
	[role='alert'] { color: var(--ansi-1); }
</style>
