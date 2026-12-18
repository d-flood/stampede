<script lang="ts">
	import type { Marks } from '#lib/attention.ts';
	import { rigs, type Agent, type Rig } from '#lib/config.svelte.ts';
	import type { Chat, Device, ServerMessage, Terminal } from '#lib/device.svelte.ts';
	import { DRAWER } from '#lib/owner.ts';
	import { tabKey } from '#lib/tabs.ts';
	import { form } from '#lib/form.ts';
	import { supports } from '#lib/host-features.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { running } from '#lib/shell/close-terminal.ts';
	import LaunchpadCards from '#lib/shell/LaunchpadCards.svelte';
	import { loadChatView, loadCloseTerminal, loadTerminalView } from '#lib/shell/lazy.ts';
	import { drawerItems, drawerMenu } from '#lib/shell/new-tab.ts';
	import type TerminalView from '#lib/shell/TerminalView.svelte';
	import { loadToolkit, ready, toolkit, type SetupStep } from '#lib/toolkit.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Tab from '#lib/ui/Tab.svelte';
	import type { Status } from '#lib/ui/TabMarks.svelte';
	import { onMount, tick, untrack, type Snippet } from 'svelte';
	import ArrowElbowDownLeft from '~icons/ph/arrow-elbow-down-left';
	import Clipboard from '~icons/ph/clipboard';
	import Copy from '~icons/ph/copy';
	import NotePencil from '~icons/ph/note-pencil';
	import Plus from '~icons/ph/plus';
	import X from '~icons/ph/x';

	type Props = {
		device: Device;
		open?: boolean;
		chats: Chat[];
		status(chat: Chat): Status;
		marks?: Map<string, Marks>;
		/** Renders a Chat's view: `active` while it's the current Tab on screen, `focused` while that Tab is open. */
		chatView: Snippet<[chat: Chat, active: boolean, focused: boolean]>;
		onclosechat(chat: Chat): void;
		/** Opens the picker listing every Rig. */
		onrigs(): void;
		onsetup?(agent: Agent, step: SetupStep): void;
	};

	let { device, open = $bindable(false), chats, status, marks, chatView, onclosechat, onrigs, onsetup }: Props = $props();

	let panel: HTMLElement;
	let terminals = $state<Terminal[]>([]);
	let chosen = $state<string>();
	let closing = $state<Terminal>();
	const views = $state<Record<string, TerminalView>>({});
	let returnTo: HTMLElement | undefined;
	let height = $state<number>();
	let drag = $state<{ y: number; height: number }>();
	let viewport = $state(window.innerHeight);
	let slidOpen = $state(false);
	let visited = $state(false);
	const onscreen = $derived(open || slidOpen);
	$effect(() => {
		if (open) visited = true;
	});

	function resize(value: number) {
		height = Math.min(viewport - 48, Math.max(160, value));
	}

	function resizeKey(event: KeyboardEvent) {
		if (event.key === 'ArrowUp') resize(panel.offsetHeight - 32);
		else if (event.key === 'ArrowDown') resize(panel.offsetHeight + 32);
		else return;
		event.preventDefault();
	}

	const canTerminal = $derived(supports(hostInfo(), 'terminals'));
	const stranded = $derived(canTerminal && !onsetup && toolkit()?.some(ready) === false);
	const visibleTerminals = $derived(canTerminal ? terminals : terminals.filter((terminal) => terminal.onOffer === false));
	const tabs = $derived([...chats.map((chat) => ({ id: chat.id, chat })), ...visibleTerminals.map((terminal) => ({ id: terminal.id, terminal }))]);
	const selectable = (tab: (typeof tabs)[number]) => ('chat' in tab ? !tab.chat.closing : tab.terminal.state !== 'closing');
	const active = $derived(tabs.find((tab) => tab.id === chosen && selectable(tab)) ?? tabs.findLast(selectable));
	const items = $derived(drawerItems(rigs(), { launch, terminal: newTerminal }));
	const menuItems = $derived(drawerMenu(items));

	onMount(() => device.listen({ message }));

	function message(message: ServerMessage) {
		switch (message.type) {
			case 'hello':
				terminals = message.terminals.filter((terminal) => terminal.owner === 'drawer');
				break;
			case 'terminals.changed':
				if (message.drawer) {
					const previous = terminals;
					const staged = message.terminals.find((terminal) => terminal.pending && !previous.some(({ id }) => id === terminal.id));
					terminals = message.terminals;
					if (staged) chosen = staged.id;
				}
				break;
			case 'terminal.created':
				if (message.terminal.owner === 'drawer') {
					if (!terminals.some((terminal) => terminal.id === message.terminal.id)) terminals.push(message.terminal);
					chosen = message.terminal.id;
				}
				break;
			case 'terminal.title':
				for (const terminal of terminals) {
					if (terminal.id === message.terminalId) terminal.label = message.label;
				}
				break;
		}
	}

	export async function toggle() {
		if (open) {
			if (panel.contains(document.activeElement)) returnTo?.focus();
			open = false;
			return;
		}
		returnTo = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
		open = true;
		await tick();
		if (active && 'terminal' in active) views[active.id]?.focus();
		else if (!active) focusStart();
		else if (form() === 'phone') panel.focus();
	}

	function focusStart() {
		((form() === 'desktop' && panel.querySelector<HTMLElement>('.start button.primary')) || panel).focus();
	}

	function enter() {
		untrack(() => {
			if (!open) return;
			void loadToolkit();
			if (panel.contains(document.activeElement) || document.activeElement === document.body) focusStart();
		});
	}

	/** Opens the Drawer on one of its Tabs. */
	export async function show(id: string) {
		chosen = id;
		if (!open) await toggle();
	}

	/** The Chat the Drawer shows, while it's open. */
	export function shownChat() {
		return open && active && 'chat' in active ? active.id : undefined;
	}

	export function ownsFocus() {
		return open && panel.contains(document.activeElement);
	}

	export function menu() {
		return menuItems;
	}

	export function newTerminal() {
		if (!canTerminal) return;
		void loadTerminalView();
		device.send({ type: 'terminal.create', owner: 'drawer' });
	}

	function launch(rig: Rig) {
		void loadChatView();
		device.send({ type: 'chat.create', owner: 'drawer', rig: rig.name });
	}

	export function closeActiveTab() {
		if (active) closeTab(active.id);
	}

	function slid(event: TransitionEvent) {
		if (event.target === panel && event.propertyName === 'transform') slidOpen = open;
	}

	function keydown(event: KeyboardEvent) {
		if (event.code !== 'Backquote' || !event.ctrlKey || event.altKey || event.shiftKey || event.metaKey) return;
		event.preventDefault();
		event.stopPropagation();
		toggle();
	}

	function closeTab(id: string, confirmed = false) {
		const chat = chats.find((chat) => chat.id === id);
		if (chat) return onclosechat(chat);
		const terminalId = id;
		const terminal = terminals.find((terminal) => terminal.id === terminalId);
		if (!confirmed && terminal && running(terminal)) {
			closing = terminal;
			return;
		}
		closing = undefined;
		if (terminalId === active?.id) {
			const index = tabs.findIndex((tab) => tab.id === terminalId);
			const neighbor = tabs.slice(index + 1).find(selectable) ?? tabs.slice(0, index).findLast(selectable);
			if (neighbor) chosen = neighbor.id;
			else panel.focus();
		}
		device.send({ type: 'terminal.close', terminalId });
	}
</script>

<svelte:window onkeydowncapture={keydown} bind:innerHeight={viewport} />

<section aria-label="Drawer" tabindex="-1" class:open class:offscreen={!onscreen} class:phone={form() === 'phone'} class:dragging={!!drag} inert={!open} bind:this={panel} style:height={form() === 'desktop' && height ? `${height}px` : undefined} ontransitionend={slid}>
	<div class="strip">
		<div role="tablist" aria-label="Drawer Tabs">
			{#each tabs as tab (tab.id)}
				{@const identity = tabKey(DRAWER, tab.id)}
				{#if 'chat' in tab}
					{@const chat = tab.chat}
					{#if selectable(tab)}
						<Menu context items={[{ label: 'Close', onselect: () => closeTab(tab.id) }]}>
							{#snippet trigger(props)}
								<Tab {identity}
									{...props}
									variant="agent"
									agent={chat.agent}
									dormant={chat.dormant}
									status={chat.dormant ? undefined : status(chat)}
									fresh={!chat.title}
									{...marks?.get(chat.id)}
									label={chat.title ?? chat.rig}
									tooltip={chat.title && `${chat.title}\n${chat.rig}`}
									active={tab.id === active?.id}
									onclose={() => closeTab(tab.id)}
									onclick={() => (chosen = tab.id)}
								/>
							{/snippet}
						</Menu>
					{:else}
						<Tab {identity} variant="agent" agent={chat.agent} label={chat.title ?? chat.rig} closing />
					{/if}
				{:else if selectable(tab)}
					<Menu context items={[{ label: 'Close', onselect: () => closeTab(tab.id) }]}>
						{#snippet trigger(props)}
							<Tab {identity}
								{...props}
								variant="terminal"
								label={tab.terminal.label}
								ended={tab.terminal.state === 'ended'}
								active={tab.id === active?.id}
								onclose={() => closeTab(tab.id)}
								onclick={() => (chosen = tab.id)}
							/>
						{/snippet}
					</Menu>
				{:else}
					<Tab {identity} variant="terminal" label={tab.terminal.label} closing />
				{/if}
			{/each}
		</div>
		{#if menuItems.length}
			<Menu items={menuItems}>
				{#snippet trigger(props)}
					<IconButton {...props} label="New Drawer Tab" title="New tab (Ctrl/Cmd+T)"><Plus /></IconButton>
				{/snippet}
			</Menu>
		{/if}
		<span class="fill"></span>
		{#if form() === 'desktop' && active && 'terminal' in active && views[active.id]}
			{@const controls = views[active.id].controls()}
			{#if controls.ended}
				<IconButton label="Copy mode" onclick={controls.copy}><Copy /></IconButton>
			{:else}
				<IconButton label="Paste" title="Paste" disabled={!controls.live} onclick={controls.paste}><Clipboard /></IconButton>
				<IconButton label="Newline" title="Insert newline (Shift+Enter)" disabled={!controls.live} onclick={controls.newline}><ArrowElbowDownLeft /></IconButton>
				<IconButton label="Composer" title="Composer" pressed={controls.composing} onclick={controls.compose}><NotePencil /></IconButton>
			{/if}
		{/if}
		{#if form() === 'phone'}
			<IconButton label="Close Drawer" onclick={toggle}><X /></IconButton>
		{/if}
	</div>
	<div class="tabs">
		{#if onscreen && !active}
			<div class="start" {@attach enter}>
				<div class="pad">
					<h2>Drawer</h2>
					<p>{canTerminal ? 'Chats and Terminals' : 'Chats'} that belong to no Project, for quick one-offs.{#if stranded} Open a Project on this Host to set up an Agent.{/if}</p>
					<LaunchpadCards {items} shown={4} agents={toolkit()} {onrigs} {onsetup} />
				</div>
			</div>
		{/if}
		{#each chats as chat (chat.id)}
			{@render chatView(chat, onscreen && chat.id === active?.id, open && chat.id === active?.id)}
		{/each}
		{#if open || visited}
			{#each visibleTerminals as terminal (terminal.id)}
				{#await loadTerminalView() then { default: TerminalView }}
					<TerminalView
						bind:this={views[terminal.id]}
						{device}
						terminalId={terminal.id}
						pending={terminal.pending}
						active={terminal.id === active?.id}
						displayed={open}
						focused={open && terminal.id === active?.id}
						toolbar={form() === 'phone'}
						ended={terminal.state === 'ended'}
					>
						{#if terminal.state === 'ended'}
							<div class="ended" role="status">
								<span>Lost to a Host reboot; showing its last output.</span>
								<Button onclick={() => closeTab(terminal.id)}>Dismiss</Button>
							</div>
						{/if}
					</TerminalView>
				{/await}
			{/each}
		{/if}
	</div>
	{#if form() === 'desktop'}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focusable separators support keyboard resizing.) -->
		<div
			class="grip"
			role="separator"
			aria-label="Resize Drawer"
			aria-orientation="horizontal"
			tabindex="0"
			onkeydown={resizeKey}
			onpointerdown={(event) => {
				if (event.button !== 0) return;
				event.preventDefault();
				drag = { y: event.clientY, height: panel.offsetHeight };
				event.currentTarget.setPointerCapture(event.pointerId);
			}}
			onpointermove={(event) => {
				if (drag && event.currentTarget.hasPointerCapture(event.pointerId)) resize(drag.height + event.clientY - drag.y);
			}}
			onpointerup={(event) => event.currentTarget.releasePointerCapture(event.pointerId)}
			onlostpointercapture={() => (drag = undefined)}
		></div>
	{/if}
</section>

{#if closing}
	{#await loadCloseTerminal() then { default: CloseTerminal }}
		<CloseTerminal bind:terminal={closing} onclose={(terminal) => closeTab(terminal.id, true)} />
	{/await}
{/if}

<style>
	section {
		position: fixed;
		top: 0;
		right: 0;
		left: 0;
		z-index: 10;
		display: flex;
		flex-direction: column;
		height: 50dvh;
		border-bottom: var(--border-width) solid var(--border-strong);
		background: var(--color-bg);
		outline: none;
		transform: translateY(-100%);
		transition:
			transform var(--dur-med) ease-out,
			box-shadow var(--dur-med);
	}

	.offscreen {
		content-visibility: hidden;
	}

	.open {
		box-shadow:
			var(--shadow-float),
			0 0 0 100vmax color-mix(in oklab, var(--ansi-0) 35%, transparent);
		transform: none;
	}

	.dragging {
		transition: none;
	}

	.grip {
		position: absolute;
		right: 0;
		bottom: 0;
		left: 0;
		z-index: 1;
		display: grid;
		place-items: center;
		height: var(--space-3);
		cursor: row-resize;
		touch-action: none;
		user-select: none;
	}

	.grip::after {
		content: '';
		width: calc(2 * var(--tile));
		height: var(--space-1);
		border-radius: var(--radius-pill);
		background: var(--border-strong);
	}

	.grip:hover::after,
	.grip:focus-visible::after,
	.dragging .grip::after {
		background: var(--muted-fg);
	}

	.grip:focus-visible {
		outline: none;
	}

	section:not(.phone) {
		border-radius: 0 0 var(--radius-xl) var(--radius-xl);
		overflow: clip;
	}

	.phone {
		bottom: 0;
		height: auto;
	}

	.strip {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		padding: 0 var(--space-2);
		border-bottom: var(--border-width) solid var(--border);
		background: var(--color-bg);
	}

	[role='tablist'] {
		display: flex;
		flex: 0 1 auto;
		align-self: stretch;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
		min-height: calc(var(--target-min) + 2 * var(--space-2));
		overflow-x: auto;
		scrollbar-width: none;
	}

	.fill {
		flex: 1;
	}

	.ended {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		padding: var(--space-2);
		border-bottom: var(--border-width) solid var(--border);
		color: var(--muted-fg);
	}

	.tabs {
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

	section:not(.phone) .pad > :is(h2, p) {
		text-align: center;
	}

	.phone .start {
		padding: var(--space-6) var(--space-4);
	}

	.phone .pad {
		margin: 0;
	}
</style>
