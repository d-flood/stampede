<script lang="ts">
	import { chooseThread, currentThread, home, threadTitle, turnedOff, type Assistant, type Thread } from '#lib/assistants.svelte.ts';
	import type { Marks } from '#lib/attention.ts';
	import { turnOn, type Retiring } from '#lib/automations/retire.ts';
	import { agentNames, hostName, rigs, runsOn, type Agent, type Rig } from '#lib/config.svelte.ts';
	import type { Chat, Device, ServerMessage } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import { assistantKey } from '#lib/owner.ts';
	import LaunchpadCards from '#lib/shell/LaunchpadCards.svelte';
	import { loadEarlierSessions, loadHomeProjects, loadNewSession, loadRetire } from '#lib/shell/lazy.ts';
	import { rigItems } from '#lib/shell/new-tab.ts';
	import { sidebarPosition, tabPlacement } from '#lib/sidebar.svelte.ts';
	import { tabKey } from '#lib/tabs.ts';
	import { toolkit, type SetupStep } from '#lib/toolkit.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Select from '#lib/ui/Select.svelte';
	import Tab from '#lib/ui/Tab.svelte';
	import type { Status } from '#lib/ui/TabMarks.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import { onMount, type Snippet } from 'svelte';
	import { on } from 'svelte/events';
	import Plus from '~icons/ph/plus';

	type Props = {
		device: Device;
		showing: boolean;
		status(chat: Chat): Status;
		marks?: Map<string, Marks>;
		toggle?: Snippet;
		onshow(id: string): void;
		onclosechat(chat: Chat): void;
		drawerOpen: boolean;
		threadChats: Chat[];
		chatView: Snippet<[chat: Chat, active: boolean, focused: boolean]>;
		onrigs(): void;
		onsetup?(agent: Agent, step: SetupStep): void;
	};

	let { device, showing, status, marks, toggle, onshow, onclosechat, drawerOpen, threadChats, chatView, onrigs, onsetup }: Props = $props();

	let failed = $state.raw<{ threadId: string; chatId?: string; error: string }>();
	let threadError = $state('');
	let naming = $state(false);
	let creating = $state(false);
	let threadName = $state('');
	let threadRig = $state('');
	let defaults = $state(false);
	let pendingRig = $state('');
	let changing = $state(false);
	const targets = $derived(rigs().filter(({ agent }) => runsOn(agent)));
	let temporary = $state(false);
	let renewing = $state(false);
	let choosing = $state(false);
	let retiring = $state<Retiring & { name: string }>();
	let turning = $state(false);
	const formId = $props.id();

	const phone = $derived(form() === 'phone');
	const assistant = $derived(home());
	const disabled = $derived(!assistant && turnedOff()[0]);
	const unset = $derived(!assistant && !disabled);
	const thread = $derived(assistant && currentThread(assistant));
	const threadChat = $derived(threadChats.find(({ id }) => id === thread?.chatId));
	const missingRig = $derived(assistant && thread?.default && !targets.some(({ name }) => name === assistant.defaultRig) ? assistant.defaultRig : undefined);
	const assistantRigs = $derived({ rigs: rigItems(rigs(), chooseRig).map((item) => ({ ...item, shortcut: undefined })), tools: [], advanced: [] });

	const threadId = $derived(thread?.id);
	const bound = $derived(thread?.chatId);
	const closed = $derived(thread?.default && !!bound && !threadChat);
	const openError = $derived(failed && failed.threadId === threadId && failed.chatId === bound ? failed.error : undefined);
	$effect(() => {
		void bound;
		if (showing && threadId && !closed && !threadChat && !missingRig && !renewing && !openError) openThread(threadId);
	});

	function openThread(threadId: string) {
		failed = undefined;
		threadError = '';
		device.send({ type: 'thread.open', threadId });
	}

	function chooseRig(rig: Rig) {
		threadError = '';
		device.send(assistant ? { type: 'assistant.rig', assistantId: assistant.id, rig: rig.name, revision: assistant.revision } : { type: 'assistant.enable', rig: rig.name });
	}

	export function chooseDefault() {
		if (!assistant) return;
		threadError = '';
		pendingRig = assistant.defaultRig;
		defaults = true;
	}

	function changeDefault() {
		const rig = targets.find(({ name }) => name === pendingRig);
		if (rig && !changing) {
			changing = true;
			chooseRig(rig);
		}
	}

	export function newThread() {
		if (!assistant) return;
		renewing = false;
		threadName = '';
		threadRig = targets.some(({ name }) => name === assistant.defaultRig) ? assistant.defaultRig : targets[0]?.name ?? '';
		temporary = false;
		threadError = '';
		naming = true;
	}

	/** Keeps the latest messages in view as earlier ones load above them, until the reader scrolls up. */
	function followEnd(scroller: HTMLElement) {
		let pinned = true;
		let top = 0;
		scroller.style.overflowAnchor = 'none';
		const observer = new ResizeObserver(() => {
			if (pinned) scroller.scrollTop = scroller.scrollHeight;
			top = scroller.scrollTop;
		});
		observer.observe(scroller);
		observer.observe(scroller.firstElementChild!);
		const off = on(scroller, 'scroll', () => {
			if (scroller.scrollTop < top) {
				pinned = false;
				scroller.style.overflowAnchor = '';
			}
			top = scroller.scrollTop;
		});
		return () => {
			observer.disconnect();
			off();
		};
	}

	async function enable(id: string) {
		turning = true;
		threadError = '';
		try {
			await turnOn(id);
		} catch (caught) {
			threadError = (caught as Error).message;
		} finally {
			turning = false;
		}
	}

	export function turnOff() {
		if (assistant) retiring = { kind: 'assistant', id: assistant.id, name: 'Home' };
	}

	export const remove = ({ id, title }: Thread) => (retiring = { kind: 'thread', id, name: title });

	/** Asks what the current Thread's next Session starts with. */
	export function newSession() {
		if (thread) renewing = true;
	}

	function createThread(event: SubmitEvent) {
		event.preventDefault();
		if (creating || !assistant || !threadName.trim() || !threadRig) return;
		creating = true;
		device.send({ type: 'thread.create', assistantId: assistant.id, title: threadName, rig: threadRig, temporary: temporary || undefined });
	}

	onMount(() => device.listen({ message }));

	function message(message: ServerMessage) {
		switch (message.type) {
			case 'hello':
				failed = undefined;
				creating = false;
				changing = false;
				break;
			case 'assistants.changed':
				if (changing && message.assistants.some((home) => home.defaultRig === pendingRig)) {
					changing = false;
					defaults = false;
				}
				break;
			case 'thread.created':
				creating = false;
				chooseThread(message.assistantId, message.threadId);
				naming = false;
				break;
			case 'assistant.error':
				changing = false;
				if (!defaults && !creating && threadId && !threadChat && !missingRig) failed = { threadId, chatId: bound, error: message.error };
				else threadError = message.error;
				creating = false;
				break;
		}
	}

	export function entry(assistant: Assistant, held: Thread, dismiss?: () => void) {
		const { id, chatId, sessions } = held;
		const chat = threadChats.find((chat) => chat.id === chatId);
		const select = () => { dismiss?.(); onshow(id); };
		const close = closable(chat, held.default) ? () => onclosechat(chat) : undefined;
		return {
			identity: tabKey(assistantKey(assistant.id), chatId ?? id),
			display: {
				variant: 'agent' as const,
				agent: chat?.agent ?? (held.default ? undefined : sessions.at(-1)?.key.agent) ?? rigs().find(({ name }) => name === (held.rig ?? assistant.defaultRig))?.agent,
				dormant: !chat || chat.dormant,
				status: !chat || chat.dormant ? undefined : status(chat),
				...chat && marks?.get(chat.id),
				label: threadTitle(held)
			},
			select, close,
			menu: [
				...(held.default ? [{ label: 'Default Rig…', onselect: chooseDefault }] : []),
				{ label: 'New Session…', onselect: () => { select(); newSession(); } },
				...(close ? [{ label: 'Close Chat', onselect: close }] : []),
				...(held.default ? [] : [{ label: 'Remove Thread…', onselect: () => remove(held) }])
			]
		};
	}

	function closable(chat?: Chat, general = false): chat is Chat {
		return !!chat && (general || !chat.dormant) && !chat.closing;
	}

	export function closeActiveTab() {
		if (closable(threadChat, thread?.default)) onclosechat(threadChat);
	}

	export function shownChat() {
		return showing && !missingRig ? threadChat?.id : undefined;
	}

	export function chooseProjects() {
		choosing = true;
	}
</script>

<section aria-label="Home" hidden={!showing} class:phone>
	{#if showing && assistant && tabPlacement.chats !== 'rail'}
		<div class="strip">
			{#if sidebarPosition.side === 'left'}{@render toggle?.()}{/if}
			<div role="tablist" aria-label="Threads" onwheel={(event) => {
				if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) event.currentTarget.scrollLeft += event.deltaY;
			}}>
				{#each assistant.threads as held (held.id)}
					{@const action = entry(assistant, held)}
					<Menu context items={action.menu}>
						{#snippet trigger(props)}
							<Tab {...props} {...action.display} identity={action.identity} bottom={phone} active={held.id === thread?.id} onclick={action.select} onclose={held.default ? action.close : undefined} />
						{/snippet}
					</Menu>
				{/each}
			</div>
			<IconButton label="New Thread" title="New Thread (Ctrl/Cmd+T)" onclick={newThread}><Plus /></IconButton>
			{#if sidebarPosition.side === 'right'}<span class="fill"></span>{@render toggle?.()}{/if}
		</div>
	{/if}
	<div class="tabs">
		{#if showing && disabled}
			<div class="start">
				<div class="pad">
					<h2>Home is turned off</h2>
					<p>It keeps its Threads, memories and integrations, but does nothing. Once you turn it on, paused Automations stay paused until you resume them, and you keep directing its Linked Chats.</p>
					<div class="turn"><Button variant="primary" disabled={turning} busy={turning} onclick={() => enable(disabled.id)}>Turn on</Button></div>
					{#if threadError}<div class="trust"><InlineWarning role="alert">{threadError}</InlineWarning></div>{/if}
				</div>
			</div>
		{:else if showing && (unset || missingRig)}
			<div class="start">
				<div class="pad">
					<h2>Home</h2>
					{#if missingRig}
						<p>The Rig “{missingRig}” is no longer configured. Choose a default Rig for General and new Threads.</p>
					{:else}
						<p>One Assistant for {hostName() ?? 'this Host'}, shared by its Projects and Devices. Choose a default Rig for General and new Threads.</p>
						<p>General summarizes long conversations while you’re away. This can use your Rig’s credits.</p>
						<div class="trust"><InlineWarning>Everyone with access to this Host can read and control Home. This includes each allowed Tailscale login and each user account on this computer.</InlineWarning></div>
					{/if}
					<LaunchpadCards items={assistantRigs} shown={assistantRigs.rigs.length} agents={toolkit()} {onrigs} {onsetup} />
					{#if threadError}<div class="trust"><InlineWarning role="alert">{threadError}</InlineWarning></div>{/if}
				</div>
			</div>
		{:else if showing && thread && !threadChat && (closed || openError)}
			<div class="lost">
				<div class="start transcript" {@attach followEnd}>
					<div class="pad">
						<h2>{thread.title}</h2>
						{#if thread.sessions.length}
							{#key thread.id}
								{#await loadEarlierSessions() then { default: EarlierSessions }}<EarlierSessions {device} threadId={thread.id} sessions={thread.sessions} continuous={thread.default} active />{/await}
							{/key}
						{/if}
					</div>
				</div>
				<div class="next">
					{#if openError}<InlineWarning role="alert">{openError}</InlineWarning>{/if}
					<Button onclick={() => openThread(thread.id)}>{openError ? 'Try again' : 'Reopen Chat'}</Button>
					<Button variant="primary" onclick={newSession}>New Session…</Button>
				</div>
			</div>
		{/if}
		{#each threadChats as chat (chat.id)}
			{@const shown = !missingRig && chat.id === threadChat?.id}
			{@render chatView(chat, showing && shown, showing && !drawerOpen && shown)}
		{/each}
	</div>
</section>

{#snippet options()}
	{#each targets as { name, agent } (name)}
		<option value={name}>{name} · {agentNames[agent]}</option>
	{/each}
{/snippet}

{#if defaults && assistant}
	<Dialog bind:open={defaults} title="Default Rig" dismissible={!changing} description="General switches once it’s idle and carries over a summary or recent excerpts when available. New Threads start with this Rig unless you choose another.">
		<div class="naming">
			<Select aria-label="Default Rig" bind:value={pendingRig} disabled={changing}>{@render options()}</Select>
			<p>Home automatically summarizes long conversations in General while you’re away. This can use your Rig’s credits.</p>
			{#if threadError}<InlineWarning role="alert">{threadError}</InlineWarning>{/if}
		</div>
		{#snippet actions()}
			<Button disabled={changing} onclick={() => (defaults = false)}>Cancel</Button>
			<Button variant="primary" busy={changing} disabled={changing || pendingRig === assistant.defaultRig || !pendingRig} onclick={changeDefault}>Save</Button>
		{/snippet}
	</Dialog>
{/if}

<Dialog bind:open={naming} dismissible={!creating} title="New Thread" description="Name the conversation so you can find it again.">
	<form id="{formId}-thread" class="naming" onsubmit={createThread}>
		<TextField aria-label="Name" bind:value={threadName} disabled={creating} required maxlength={80} autocomplete="off" />
		<label for="{formId}-rig">Rig</label>
		<Select id="{formId}-rig" bind:value={threadRig} disabled={creating}>{@render options()}</Select>
		<div class="kind"><span id="{formId}-kind">Temporary</span><Toggle aria-labelledby="{formId}-kind" aria-describedby="{formId}-about" bind:checked={temporary} disabled={creating} /></div>
		<p id="{formId}-about">{temporary ? `Home keeps its personality and instructions, but gets none of your preferences, memories or earlier work and keeps nothing for later. You can’t change this once it’s created.` : `Home shares memories across Threads. Temporary Threads stay out of memory.`}</p>
		{#if temporary}<InlineWarning>The Agent still keeps its own record of the conversation, and so does your History.</InlineWarning>{/if}
		{#if threadError}<InlineWarning role="alert">{threadError}</InlineWarning>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={creating} onclick={() => (naming = false)}>Cancel</Button>
		<Button type="submit" form="{formId}-thread" variant="primary" disabled={creating || !threadName.trim() || !threadRig}>Create</Button>
	{/snippet}
</Dialog>

{#if renewing && assistant && thread}
	{#await loadNewSession() then { default: NewSession }}
		<NewSession bind:open={renewing} {device} {thread} chat={threadChat} defaultRig={thread.rig ?? assistant.defaultRig} revision={thread.default ? assistant.revision : undefined} />
	{/await}
{/if}

{#if retiring}
	{#await loadRetire() then { default: Retire }}
		<Retire bind:open={() => !!retiring, (open) => { if (!open) retiring = undefined; }} {retiring} name={retiring.name} />
	{/await}
{/if}

{#if choosing}
	{#await loadHomeProjects() then { default: HomeProjects }}<HomeProjects bind:open={choosing} />{/await}
{/if}

<style>
	section {
		grid-area: 1 / 1;
		min-width: 0;
		min-height: 0;
	}

	section:not([hidden]) {
		display: flex;
		flex-direction: column;
	}

	.strip, [role='tablist'] {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
	}

	.strip {
		min-height: calc(var(--target-min) + 2 * var(--space-2));
		padding-inline: var(--space-2);
		border-bottom: var(--border-width) solid var(--border);
	}

	.phone .strip {
		order: 1;
		padding-bottom: var(--space-2);
		border-top: var(--border-width) solid var(--border);
		border-bottom: none;
	}

	[role='tablist'] {
		align-self: stretch;
		overflow-x: auto;
		scrollbar-width: none;
	}

	.fill, .tabs {
		flex: 1;
		min-height: 0;
	}

	.start {
		display: flex;
		flex-direction: column;
		box-sizing: border-box;
		height: 100%;
		padding: var(--space-4) var(--space-6) var(--space-6);
		overflow-y: auto;
	}

	.lost {
		display: flex;
		flex-direction: column;
		height: 100%;
	}

	.lost .start {
		flex: 1;
		min-height: 0;
	}

	.next {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: flex-end;
		gap: var(--space-2);
		box-sizing: border-box;
		width: min(var(--measure), 100%);
		margin: 0 auto;
		padding: var(--space-3) var(--space-4) var(--space-4);
	}

	.next > :global(.warning) {
		flex: 1 1 16rem;
	}

	.phone .next > :global(.warning) {
		flex-basis: 100%;
	}

	.pad {
		width: min(var(--measure), 100%);
		margin: auto;
	}

	h2 {
		margin: 0;
		font: 600 var(--font-size-xl)/1.2 var(--font-ui);
	}

	.pad > p {
		margin: var(--space-1) 0 var(--space-4);
		color: var(--muted-fg);
	}

	.naming {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.naming > p {
		margin: 0;
		line-height: 1.5;
		color: var(--muted-fg);
	}

	.naming > label {
		margin-top: var(--space-2);
		font-weight: 600;
	}

	.kind {
		display: flex;
		align-items: center;
		justify-content: space-between;
		margin-top: var(--space-2);
		font-weight: 600;
	}

	.turn {
		margin-bottom: var(--space-4);
	}

	.trust {
		margin: 0 0 var(--space-4);
	}

	section:not(.phone) .pad > :is(h2, p, .turn) {
		text-align: center;
	}

	.phone .start {
		padding: var(--space-6) var(--space-4);
	}

	.phone .pad {
		margin: 0;
	}
</style>
