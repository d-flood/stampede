<script lang="ts">
	import type { Began, Thread } from '#lib/assistants.svelte.ts';
	import { attach, detach } from '#lib/chat/attachment.svelte.ts';
	import { agentNames, rigs, runsOn } from '#lib/config.svelte.ts';
	import type { Chat, Device, ServerMessage } from '#lib/device.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename } from '#lib/paths.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import Select from '#lib/ui/Select.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import { onMount, untrack } from 'svelte';

	let { open = $bindable(false), device, thread, chat, defaultRig, revision }: { open?: boolean; device: Device; thread: Thread; /** Its Chat, unless its last Session can't open. */ chat?: Chat; defaultRig: string; revision?: number; } = $props();

	const STARTS: { value: Began; label: string }[] = [{ value: 'handoff', label: 'Handoff' }, { value: 'clean', label: 'Clean start' }];
	const id = $props.id();
	const source = untrack(() => thread.default ? undefined : chat?.id);
	const attachment = untrack(() => source && attach(device, source));
	const targets = $derived(rigs().filter(({ agent }) => runsOn(agent)));
	let reviewed = untrack(() => thread.chatId);
	let reviewedRevision = untrack(() => revision);
	let rig = $state(untrack(() => (targets.find(({ name }) => !thread.default && name === chat?.rig) ?? targets.find(({ name }) => name === defaultRig) ?? targets[0])?.name ?? ''));
	const copied = $derived(thread.copied?.filter(({ current }) => current) ?? []);
	let began = $state<Began>(untrack(() => (thread.default || copied.length ? 'clean' : 'handoff')));
	let text = $state(untrack(() => (chat?.ended && chat.draft) || ''));
	let drafting = $state(false);
	let starting = $state(false);
	let error = $state('');

	const live = $derived(device.connection === 'connected');
	const busy = $derived(!!chat && (chat.status !== 'done' || !!chat.background || !!chat.queued.length || !!chat.unread?.length));
	const lost = $derived(!chat || !!chat.ended || !!chat.gone);
	const drafts = $derived(!lost && !!attachment && attachment.capabilities.sideQuestions);
	const ready = $derived(live && !busy && !drafting && !starting && targets.some(({ name }) => name === rig) && (began === 'clean' || !!text.trim()));

	onMount(() => {
		const unlisten = device.listen({ message });
		return () => {
			unlisten();
			if (drafting) stop();
			if (source) detach(device, source);
		};
	});

	function message(message: ServerMessage) {
		switch (message.type) {
			case 'hello':
				drafting = starting = false;
				break;
			case 'chat.handoff.drafted':
				if (message.chatId !== source || !drafting) break;
				drafting = false;
				text = message.text;
				break;
			case 'chat.handoff.error':
				if (message.chatId !== source || !drafting) break;
				drafting = false;
				error = message.error;
				break;
			case 'thread.renewed':
				if (message.threadId === thread.id && starting) open = false;
				break;
			case 'thread.renew.error':
				if (message.threadId !== thread.id || !starting) break;
				starting = false;
				error = message.error;
				reviewed = thread.chatId;
				reviewedRevision = revision;
				break;
		}
	}

	function draft() {
		if (!source) return;
		error = '';
		drafting = true;
		device.send({ type: 'chat.handoff', chatId: source, rig, focus: '' });
	}

	function stop() {
		drafting = false;
		if (source) device.send({ type: 'chat.handoff.cancel', chatId: source });
	}

	function start(event?: SubmitEvent) {
		event?.preventDefault();
		if (!ready) return;
		error = '';
		starting = true;
		device.send({ type: 'thread.renew', threadId: thread.id, chatId: reviewed, revision: reviewedRevision, rig, handoff: began === 'handoff' ? text : undefined });
	}
</script>

<Dialog bind:open title="New Session" description={thread.default ? 'General starts fresh with Home’s memories and instructions. Earlier messages stay in history. This Rig becomes Home’s default.' : `“${thread.title}” keeps its messages as history. The new Session’s Agent sees only what you give it.`} dismissible={!starting}>
	<form id="{id}-form" onsubmit={start}>
		<label for="{id}-rig">Rig</label>
		<Select id="{id}-rig" bind:value={rig} disabled={drafting || starting}>
			{#each targets as { name, agent } (name)}
				<option value={name}>{name} · {agentNames[agent]}</option>
			{/each}
		</Select>
		{#if !thread.default}
			<span class="label" id="{id}-start">Start with</span>
			<Segmented aria-labelledby="{id}-start" options={STARTS} bind:value={began} disabled={drafting || starting} />
		{/if}
		{#if began === 'clean' && !thread.default}
			<p>It gets none of the earlier messages, and starts with the next one you send.</p>
		{:else if began === 'handoff'}
			<label for="{id}-text">Handoff</label>
			<TextArea id="{id}-text" bind:value={text} rows={7} readonly={drafting || starting} aria-describedby="{id}-hint" placeholder="What should the new Session know?" />
			<p id="{id}-hint">{lost ? 'The last Session can’t write a Handoff, so write one yourself.' : 'Review and edit it here.'} It’s sent as the new Session’s first message.</p>
			{#if copied.length}<InlineWarning>A Handoff can repeat what this Session read from {copied.map(({ path }) => basename(path, hostInfo())).join(', ')}, which you excluded from Home.</InlineWarning>{/if}
			{#if drafting && chat}
				<div class="draft"><p role="status">{agentNames[chat.agent]} is drafting a Handoff…</p><Button size="sm" onclick={stop}>Stop</Button></div>
			{:else if drafts && chat && !text.trim()}
				<div class="draft"><Button size="sm" disabled={!live || busy || starting} onclick={draft}>Draft with {agentNames[chat.agent]}</Button></div>
			{/if}
		{/if}
		{#if busy}<InlineWarning role="status">This Thread is still working or has queued messages. Wait for it to finish, or stop it first.</InlineWarning>{/if}
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={starting} onclick={() => (open = false)}>Cancel</Button>
		<Button variant="primary" type="submit" form="{id}-form" disabled={!ready}>{starting ? 'Starting…' : 'Start Session'}</Button>
	{/snippet}
</Dialog>

<style>
	form { display: flex; flex-direction: column; gap: var(--space-2); }
	label, .label { margin-top: var(--space-2); font-weight: 600; }
	label:first-child { margin-top: 0; }
	form > :global(textarea) { max-height: 40vh; }
	p { margin: 0; color: var(--muted-fg); }
	.draft { display: flex; align-items: center; justify-content: space-between; gap: var(--space-2); }
</style>
