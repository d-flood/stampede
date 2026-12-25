<script lang="ts">
	import MessageQuote from '#lib/chat/MessageQuote.svelte';
	import RestoreFiles from '#lib/chat/RestoreFiles.svelte';
	import { agentNames } from '#lib/config.svelte.ts';
	import type { Chat, Item } from '#lib/device.svelte.ts';
	import { projectOf } from '#lib/owner.ts';
	import { plan, restore, type Plan } from '#lib/snapshots.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';

	let { open = $bindable(false), target = $bindable<number>(), chat, items, canRewind, restorable, unavailable, onrewind }: {
		open: boolean;
		target?: number;
		chat: Chat;
		items: Item[];
		canRewind: boolean;
		restorable: ReadonlyMap<number, number>;
		unavailable?: string;
		onrewind(index: number): void;
	} = $props();

	type Mode = 'conversation' | 'files' | 'both';
	let choice = $state<Mode>('conversation');
	let planned = $state.raw<Plan>();
	let busy = $state(false);
	let error = $state('');
	let reviews = $state(0);
	const mode = $derived(canRewind ? choice : 'files');
	const messages = $derived(items.flatMap((item, index) => item.kind === 'user' ? [{ item, index }] : []));
	const selected = $derived(messages.find(({ index }) => index === target));
	const turn = $derived(selected?.item.rewindFrom ?? target);
	const boundary = $derived(mode === 'files' ? target : turn);
	const first = $derived(messages.find(({ index }) => index === boundary));
	const number = $derived(messages.findIndex(({ index }) => index === boundary) + 1);
	const selectedNumber = $derived(messages.findIndex(({ index }) => index === target) + 1);
	const snapshot = $derived(boundary === undefined ? undefined : restorable.get(boundary));
	const project = $derived(projectOf(chat));
	const options: { value: Mode; label: string; disabled?: boolean }[] = $derived([
		{ value: 'conversation', label: 'Conversation' },
		{ value: 'files', label: 'Files', disabled: target === undefined || !restorable.has(target) },
		{ value: 'both', label: 'Both', disabled: turn === undefined || !restorable.has(turn) }
	]);
	const title = $derived(target === undefined ? 'Choose where to rewind' : !first ? 'Rewind unavailable' : mode === 'files' ? `Restore files before message ${number}?` : `Rewind before message ${number}?`);
	const action = $derived(mode === 'files' ? 'Restore files' : mode === 'both' ? 'Rewind both' : 'Rewind conversation');
	const blocked = $derived(busy || !!unavailable || (mode !== 'conversation' && (!planned || !!error || !(planned.restore.length + planned.delete.length))));

	$effect(() => {
		if (!open) choice = 'conversation';
		planned = undefined;
		error = '';
		if (!open || mode === 'conversation' || !project || !snapshot) return;
		void reviews;
		let current = true;
		plan(project, snapshot).then((result) => {
			if (current) planned = result;
		}, (cause) => {
			if (current) error = cause.message;
		});
		return () => (current = false);
	});

	async function confirm() {
		if (blocked || !first) return;
		if (mode === 'conversation') {
			onrewind(first.index);
			open = false;
			return;
		}
		if (!planned || !project || !snapshot) return;
		busy = true;
		try {
			const rewind = mode === 'both' ? { chat: chat.id, index: first.index } : undefined;
			await restore(project, snapshot, { revision: planned.revision, rewind });
			open = false;
		} catch (cause) {
			error = cause instanceof Error ? cause.message : String(cause);
		} finally {
			busy = false;
		}
	}
</script>

<Dialog bind:open {title} dismissible={!busy}>
	{#if target === undefined}
		<p>Choose a message to review what you can rewind.</p>
		<div class="messages">
			{#each messages as message, index (message.index)}
				<Card onclick={() => (target = message.index)}><span class="from">Message {index + 1}</span>{' · '}<span class="text">{message.item.text || `${message.item.images} attached images`}</span></Card>
			{/each}
			{#if !messages.length}<p>No user messages to rewind.</p>{/if}
		</div>
	{:else if selected && first}
		<MessageQuote item={first.item} />
		{#if canRewind}
			<div class="choice"><Segmented aria-label="What to rewind" {options} bind:value={choice} disabled={busy} /></div>
		{/if}
		{#if boundary !== target}
			<p>Codex rewinds whole turns. Message {selectedNumber} belongs to the turn that started at message {number}.</p>
		{/if}
		{#if mode === 'files'}
			<p>The conversation stays unchanged.</p>
		{:else}
			<p>{agentNames[chat.agent]} will remove <strong>message {number} and everything after it</strong>, including attachments, replies and tool results.</p>
		{/if}
		{#if mode === 'conversation'}
			<p>Files stay unchanged.</p>
			{#if !snapshot}
				<p>{project ? 'No Snapshot is available for this turn.' : 'File restore is available only in a Project.'}</p>
			{:else if target !== turn && !restorable.has(target)}
				<p>Choose Both to restore files from the start of the turn.</p>
			{/if}
		{:else if !snapshot}
			<InlineWarning>No Snapshot is available for this message.</InlineWarning>
		{:else if planned}
			<RestoreFiles {planned} />
		{:else if !error}
			<Loading label="Checking files…" />
		{/if}
		<p>Commits and external actions stay in place.</p>
		{#if unavailable && !busy}<InlineWarning role="status">{unavailable}</InlineWarning>{/if}
	{:else if busy}
		<Loading label="Rewinding…" />
	{:else}
		<p>This message is no longer in the conversation.</p>
	{/if}
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	{#snippet actions()}
		<Button disabled={busy} onclick={() => (open = false)}>Cancel</Button>
		{#if selected && first}
			{#if error}
				<Button onclick={() => reviews++}>Review again</Button>
			{:else}
				<Button variant="primary" tone="danger" disabled={blocked} {busy} onclick={confirm}>{action}</Button>
			{/if}
		{/if}
	{/snippet}
</Dialog>

<style>
	p { margin: 0 0 var(--space-3); color: var(--muted-fg); }
	strong { color: var(--color-fg); }
	.choice { margin: 0 0 var(--space-3); }
	.messages { display: flex; flex-direction: column; gap: var(--space-2); max-height: 55dvh; overflow-y: auto; }
	.from { color: var(--muted-fg); }
	.text { white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
