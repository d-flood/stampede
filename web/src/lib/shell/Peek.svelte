<script lang="ts">
	import Activity from '#lib/chat/Activity.svelte';
	import { subagents } from '#lib/chat/agents.ts';
	import { attach, detach } from '#lib/chat/attachment.svelte.ts';
	import RequestCard from '#lib/chat/RequestCard.svelte';
	import { agentNames, logos } from '#lib/chat/sessions.ts';
	import Text from '#lib/chat/Text.svelte';
	import type { Answer, ChatSummary, Device, Item } from '#lib/device.svelte.ts';
	import type { Cursor } from '#lib/files.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { fileLink } from '#lib/links.ts';
	import Composer from '#lib/shell/Composer.svelte';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import type { Status } from '#lib/ui/TabMarks.svelte';
	import { onDestroy, onMount, untrack, type Snippet } from 'svelte';
	import ArrowSquareOut from '~icons/ph/arrow-square-out';
	import ArrowUp from '~icons/ph/arrow-up-bold';
	import X from '~icons/ph/x';

	type Props = {
		device: Device;
		chat: ChatSummary;
		items: Item[];
		status?: Status;
		failed?: boolean;
		project: string;
		age?: string;
		/** The row's leading mark, in place of the Agent's logo. */
		lead?: Snippet;
		onopen(): void;
		onclose(): void;
		onfile(path: string, cursor?: Cursor): void;
		/** Whether the user must first settle where a Thread acts. Runs `proceed` once they have. */
		divert?(proceed: () => void): boolean;
	};

	let { device, chat, items, status, failed, project, age, lead, onopen, onclose, onfile, divert }: Props = $props();

	const id = untrack(() => chat.id);
	const heldDevice = untrack(() => device);
	const attachment = attach(heldDevice, id);
	onDestroy(() => detach(heldDevice, id));
	onMount(() => heldDevice.listen({ message: (message) => message.type === 'chat.resolved' && message.chatId === id && onclose() }));

	let card = $state<HTMLElement>();
	let composer = $state<Composer>();
	const Logo = $derived(logos[chat.agent]);
	const agent = $derived(chat.agent === 'claude-code' ? 'Claude' : agentNames[chat.agent]);
	const live = $derived(device.connection === 'connected');
	const turn = $derived(chat.status === 'done' && !chat.dormant ? items.slice(items.findLastIndex((item) => item.kind === 'user') + 1) : items);
	const message = $derived(turn.findLast((item) => item.kind === 'text'));
	const outcome = $derived(chat.status === 'done' && !chat.dormant ? turn.findLast((item) =>
		(item.kind === 'notice' && (item.notice === 'error' || item.notice === 'limit')) ||
		(item.kind === 'text' && item.phase === 'final' && !item.streaming && item.text.trim())) : undefined);
	const notice = $derived(outcome?.kind === 'notice' ? outcome : undefined);
	const request = $derived(attachment.requests[0]);
	const asker = $derived(request?.subagent && subagents(items).find(({ subagent }) => subagent.id === request.subagent)?.subagent.task);
	const mark = $derived(failed || notice?.notice === 'error' ? 'failed' : chat.dormant ? 'dormant' : status);

	export function focus() {
		card?.focus();
	}

	function keydown(event: KeyboardEvent) {
		if (event.key !== ' ' || event.target !== card) return;
		event.preventDefault();
		onclose();
	}

	function reply(text: string) {
		if (!text.trim() || !live) return false;
		if (divert?.(() => reply(text) && composer?.clear())) return false;
		heldDevice.send({ type: 'chat.send', chatId: id, text, queue: false });
		onclose();
		return true;
	}

	function answer(requestId: string, answer: Answer) {
		const respond = () => heldDevice.send({ type: 'chat.answer', chatId: id, requestId, answer });
		if (('allow' in answer && !answer.allow) || !divert?.(respond)) respond();
	}

	function openLink(event: MouseEvent) {
		const anchor = (event.target as Element).closest<HTMLElement>('.text a.file');
		if (!anchor) return;
		event.preventDefault();
		const file = fileLink(anchor.getAttribute('href')!, hostInfo());
		if (file) onfile(file.path, file.cursor);
	}
</script>

<!-- svelte-ignore a11y_no_static_element_interactions (Takes focus on opening, so Space closes it before reaching any control.) -->
<div bind:this={card} class="peek" tabindex="-1" data-autofocus onkeydown={keydown} onclick={openLink}>
	<header>
		<span class="lead">{#if lead}{@render lead()}{:else}<Logo />{/if}</span>
		<span class="who">
			<span class="title">{chat.title ?? chat.rig}</span>
			<span class="meta">{project} · {chat.rig}{#if mark || age}{' · '}<span class:failed={mark === 'failed'}>{[mark, age].filter(Boolean).join(' ')}</span>{/if}</span>
		</span>
		<IconButton label="Open Chat" title="Open Chat" onclick={onopen}><ArrowSquareOut /></IconButton>
		<IconButton label="Close" title="Close" onclick={onclose}><X /></IconButton>
	</header>
	<div class="body">
		{#if message}
			<div class="message"><Text item={message} /></div>
		{:else if !notice && !attachment.attached}
			<Loading label="Loading…" />
		{/if}
		{#if notice}<p class="notice" class:failed={notice.notice === 'error'}>{notice.text}</p>{/if}
		{#if request}
			{#key request.id}
				<RequestCard {request} {agent} {asker} disabled={!live} onanswer={(chosen) => answer(request.id, chosen)} />
			{/key}
		{:else if chat.status !== 'done'}
			<Activity status={chat.status} activity={chat.activity} />
		{:else if !chat.dormant}
			<Composer bind:this={composer} id="peek:{chat.id}" placeholder="Reply to {agent}" clips={false} line disabled={!live} onsend={reply}>
				{#snippet actions(text, clear)}
					<Button variant="primary" round aria-label="Send" disabled={!text.trim() || !live} onmousedown={(event) => event.preventDefault()} onclick={() => reply(text) && clear()}><ArrowUp /></Button>
				{/snippet}
			</Composer>
		{/if}
	</div>
</div>

<style>
	.peek {
		display: flex;
		flex-direction: column;
		min-height: 0;
		outline: none;
	}

	header {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4);
		border-bottom: var(--border-width) solid var(--border);
	}

	.lead {
		display: inline-grid;
		flex: none;
		place-items: center;
		width: 1.25em;
		height: 1.25em;
	}

	.who {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-width: 0;
	}

	.title,
	.meta {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.failed {
		color: var(--ansi-1);
	}

	.notice {
		margin: 0;
		overflow-wrap: anywhere;
	}

	.title {
		font-weight: 600;
	}

	.meta {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
	}

	.body {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-height: 0;
		padding: var(--space-4);
		overflow-y: auto;
	}

	.message {
		flex: none;
		max-height: var(--peek-message);
		overflow-y: auto;
		line-height: 1.55;
	}
</style>
