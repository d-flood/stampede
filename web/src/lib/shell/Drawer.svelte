<script lang="ts">
	import type { Marks } from '#lib/attention.ts';
	import { hostName, rigs, type Agent, type Rig } from '#lib/config.svelte.ts';
	import type { Chat, Device, Project, ServerMessage, Terminal } from '#lib/device.svelte.ts';
	import { assistantFor, assistantOfThread, assistants, chooseThread, currentThread, home, nameOf, threadOf, turnedOff, type Assistant, type Located, type Thread } from '#lib/assistants.svelte.ts';
	import { turnOn, type Retiring } from '#lib/automations/retire.ts';
	import { openIntegrations } from '#lib/integrations.svelte.ts';
	import { openMemory } from '#lib/memory.svelte.ts';
	import { assistantKey, DRAWER } from '#lib/owner.ts';
	import { tabKey } from '#lib/tabs.ts';
	import { form } from '#lib/form.ts';
	import { supports } from '#lib/host-features.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename, shortenHome } from '#lib/paths.ts';
	import { terminalPromoted } from '#lib/terminal-launcher.svelte.ts';
	import { running } from '#lib/shell/close-terminal.ts';
	import LaunchpadCards from '#lib/shell/LaunchpadCards.svelte';
	import { loadChatView, loadCloseTerminal, loadEarlierSessions, loadHomeProjects, loadNewSession, loadRetire, loadTerminalView } from '#lib/shell/lazy.ts';
	import { drawerItems, drawerMenu, rigItems } from '#lib/shell/new-tab.ts';
	import type TerminalView from '#lib/shell/TerminalView.svelte';
	import { loadToolkit, ready, toolkit, type SetupStep } from '#lib/toolkit.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Counted from '#lib/ui/Counted.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import Tab from '#lib/ui/Tab.svelte';
	import type { Status } from '#lib/ui/TabMarks.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import { onMount, tick, untrack, type Snippet } from 'svelte';
	import { on } from 'svelte/events';
	import ArrowElbowDownLeft from '~icons/ph/arrow-elbow-down-left';
	import Clipboard from '~icons/ph/clipboard';
	import Copy from '~icons/ph/copy';
	import DotsThree from '~icons/ph/dots-three';
	import Eye from '~icons/ph/eye';
	import GitBranch from '~icons/ph/git-branch';
	import NotePencil from '~icons/ph/note-pencil';
	import Plus from '~icons/ph/plus';
	import Power from '~icons/ph/power';
	import Brain from '~icons/ph/brain';
	import PuzzlePiece from '~icons/ph/puzzle-piece';
	import X from '~icons/ph/x';

	type Props = {
		device: Device;
		open?: boolean;
		chats: Chat[];
		/** The Chats that hold Threads. */
		threadChats?: Chat[];
		/** The Focused Project. */
		project?: Project;
		labels: Map<string, string>;
		status(chat: Chat): Status;
		marks?: Map<string, Marks>;
		/** Renders a Chat's view: `active` while it's the current Tab on screen, `focused` while that Tab is open. */
		chatView: Snippet<[chat: Chat, active: boolean, focused: boolean]>;
		onclosechat(chat: Chat): void;
		/** Opens the picker listing every Rig. */
		onrigs(): void;
		onsetup?(agent: Agent, step: SetupStep): void;
		/** Asks for another checkout for a Thread that lost its own. */
		ontarget(thread: Thread): void;
		divert?(thread: Thread, proceed: () => void): boolean;
	};

	type Place = 'tabs' | 'home' | 'project';
	const CHOSEN = 'stampede-drawer-tab';

	let { device, open = $bindable(false), chats, threadChats = [], project, labels, status, marks, chatView, onclosechat, onrigs, onsetup, ontarget, divert }: Props = $props();

	let panel: HTMLElement;
	let terminals = $state<Terminal[]>([]);
	let chosen = $state(sessionStorage.getItem(CHOSEN) ?? undefined);
	let place = $state<Place>('tabs');
	/** The Project assistant whose Thread was asked for, until the user turns back to the Focused Project's. */
	let asked = $state<string>();
	let located = $state.raw<Located & { project: string }>();
	let locateError = $state('');
	let failed = $state.raw<{ threadId: string; chatId?: string; error: string }>();
	let threadError = $state('');
	let naming = $state(false);
	let creating = $state(false);
	let threadName = $state('');
	let temporary = $state(false);
	let renewing = $state(false);
	let choosing = $state(false);
	let retiring = $state<Retiring & { name: string }>();
	let turning = $state(false);
	const formId = $props.id();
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
	$effect(() => {
		if (chosen) sessionStorage.setItem(CHOSEN, chosen);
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
	const stranded = $derived(hostInfo().edition !== 'work' && !onsetup && toolkit()?.some(ready) === false);
	const tabs = $derived([...chats.map((chat) => ({ id: chat.id, chat })), ...terminals.map((terminal) => ({ id: terminal.id, terminal }))]);
	const selectable = (tab: (typeof tabs)[number]) => ('chat' in tab ? !tab.chat.closing : tab.terminal.state !== 'closing');
	const active = $derived(tabs.find((tab) => tab.id === chosen && selectable(tab)) ?? tabs.findLast(selectable));
	const items = $derived(drawerItems(rigs(), { launch, terminal: newTerminal }));
	const menuItems = $derived(drawerMenu(items));

	const projectId = $derived(project?.id);
	const at = $derived(place === 'project' && !project && !asked ? 'tabs' : place);
	const places = $derived<{ value: Place; label: string }[]>([{ value: 'tabs', label: 'Drawer' }, { value: 'home', label: 'Home' }, ...(project || asked ? [{ value: 'project' as const, label: 'Project' }] : [])]);
	const own = $derived(located?.project === project?.id ? located : undefined);
	const assistant = $derived(at === 'project' ? assistants().find(({ id }) => id === (asked ?? own?.assistant)) : home());
	const disabled = $derived(at === 'tabs' || assistant ? undefined : turnedOff().find(({ id, project }) => (at === 'home' ? !project : id === (asked ?? own?.assistant))));
	const unset = $derived(!assistant && !disabled && (at === 'home' || (at === 'project' && !!own && !own.assistant)));
	const who = $derived(assistant || disabled ? nameOf((assistant ?? disabled)!.id) : at === 'project' && own ? basename(own.path, hostInfo()) : 'Home');
	const called = $derived((assistant ?? disabled)?.project ? `the ${who} assistant` : who);
	const startable = $derived(!!assistant && (at === 'home' || own?.assistant === assistant.id));
	const here = $derived(project && (labels.get(project.id) ?? basename(project.path, hostInfo())));
	const thread = $derived(assistant && currentThread(assistant));
	const threadChat = $derived(threadChats.find(({ id }) => id === thread?.chatId));
	/** The default Rig's name once it's no longer configured, while the Thread still needs one to start. */
	const missingRig = $derived(assistant && !rigs().some(({ name }) => name === assistant.defaultRig) && (threadChat ? threadChat.dormant && !threadChat.agentSession : !thread?.sessions.length) ? assistant.defaultRig : undefined);
	const assistantRigs = $derived({ rigs: rigItems(rigs(), chooseRig).map((item) => ({ ...item, shortcut: undefined })), tools: [], advanced: [] });
	const showing = $derived(open && at !== 'tabs');
	const known = $derived(assistants().map(({ id }) => id).join());

	const threadId = $derived(thread?.id);
	const bound = $derived(thread?.chatId);
	const openError = $derived(failed && failed.threadId === threadId && failed.chatId === bound ? failed.error : undefined);
	$effect(() => {
		void bound;
		if (showing && threadId && !threadChat && !missingRig && !renewing && !openError) openThread(threadId);
	});

	$effect(() => {
		void projectId;
		asked = undefined;
	});

	$effect(() => {
		void known;
		const id = open && at === 'project' ? projectId : undefined;
		if (!id) return;
		let stale = false;
		assistantFor(id).then(
			(found) => !stale && ((located = { ...found, project: id }), (locateError = '')),
			(error: Error) => !stale && ((located = undefined), (locateError = error.message))
		);
		return () => (stale = true);
	});

	function openThread(threadId: string) {
		failed = undefined;
		threadError = '';
		device.send({ type: 'thread.open', threadId });
	}

	function chooseRig(rig: Rig) {
		threadError = '';
		device.send(assistant ? { type: 'assistant.rig', assistantId: assistant.id, rig: rig.name, revision: assistant.revision } : { type: 'assistant.enable', rig: rig.name, projectId: at === 'project' ? project?.id : undefined });
	}

	export function newThread() {
		if (!startable) return;
		renewing = false;
		threadName = '';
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

	const turnOff = ({ id }: Assistant) => (retiring = { kind: 'assistant', id, name: called });
	const remove = ({ id, title }: Thread) => (retiring = { kind: 'thread', id, name: title });

	/** Asks what the current Thread's next Session starts with. */
	export function newSession() {
		renewing = true;
	}

	function createThread(event: SubmitEvent) {
		event.preventDefault();
		if (creating || !assistant || !threadName.trim()) return;
		creating = true;
		device.send({ type: 'thread.create', assistantId: assistant.id, title: threadName, temporary: temporary || undefined, projectId: assistant.project && project?.id });
	}

	onMount(() => device.listen({ message }));

	function message(message: ServerMessage) {
		switch (message.type) {
			case 'hello':
				failed = undefined;
				creating = false;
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
					place = 'tabs';
				}
				break;
			case 'thread.created':
				creating = false;
				chooseThread(message.assistantId, message.threadId);
				naming = false;
				break;
			case 'assistant.error':
				if (!creating && threadId && !threadChat && !missingRig) failed = { threadId, chatId: bound, error: message.error };
				else threadError = message.error;
				creating = false;
				break;
			case 'terminal.title':
				for (const terminal of terminals) {
					if (terminal.id === message.terminalId) terminal.label = message.label;
				}
				break;
		}
	}

	export function close() {
		if (panel.contains(document.activeElement)) returnTo?.focus();
		open = false;
	}

	/** Opens the Drawer at `to`, turns to it from the other place, or closes the Drawer if it's already there. */
	export async function toggle(to: Place = 'tabs') {
		if (open && at === to) return close();
		if (!open) returnTo = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
		place = to;
		open = true;
		await tick();
		if (to !== 'tabs') {
			if (!threadChat || form() === 'phone') focusStart();
		} else if (active && 'terminal' in active) views[active.id]?.focus();
		else if (!active) focusStart();
		else if (form() === 'phone') panel.focus();
	}

	/** Opens the Focused Project's assistant, and with `start` a new Thread of it. */
	export async function showProject(start = false) {
		await tick();
		asked = undefined;
		if (!open || at !== 'project') await toggle('project');
		if (!start || !project) return;
		const { id } = project;
		const found = await assistantFor(id).catch(() => undefined);
		if (!found || projectId !== id) return;
		located = { ...found, project: id };
		newThread();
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

	/** Opens the Drawer on one of its Tabs, or on a Thread, by its own id or its Chat's. */
	export async function show(id: string) {
		const held = threadOf(id) ?? assistantOfThread(id)?.threads.find((thread) => thread.id === id);
		const keeper = held && assistantOfThread(held.id);
		if (keeper) chooseThread(keeper.id, held.id);
		else chosen = id;
		asked = keeper?.project && keeper.id;
		const to = !keeper ? 'tabs' : keeper.project ? 'project' : 'home';
		if (!open || at !== to) await toggle(to);
	}

	/** The Chat the Drawer shows, while it's open. */
	export function shownChat() {
		if (at !== 'tabs') return open && !missingRig ? threadChat?.id : undefined;
		return open && active && 'chat' in active ? active.id : undefined;
	}

	export function ownsFocus() {
		return open && panel.contains(document.activeElement);
	}

	export function showsThreads() {
		return showing;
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
		if (at !== 'tabs') {
			if (closable(threadChat)) onclosechat(threadChat);
		} else if (active) closeTab(active.id);
	}

	/** Whether a Thread's Chat has an Agent to stop. */
	const closable = (chat?: Chat): chat is Chat => !!chat && !chat.dormant && !chat.closing;

	function slid(event: TransitionEvent) {
		if (event.target === panel && event.propertyName === 'transform') slidOpen = open;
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

<svelte:window bind:innerHeight={viewport} />

<section aria-label="Drawer" tabindex="-1" class:open class:offscreen={!onscreen} class:phone={form() === 'phone'} class:dragging={!!drag} inert={!open} bind:this={panel} style:height={form() === 'desktop' && height ? `${height}px` : undefined} ontransitionend={slid}>
	<div class="strip">
		<Segmented aria-label="Show" options={places} bind:value={() => at, (to) => ((place = to), (asked = undefined))} />
		{#if at !== 'tabs'}
			{#if assistant}
				<div class="threads">
					<div role="tablist" aria-label="Threads">
						{#each assistant.threads as held (held.id)}
							{@const { id, title, chatId, sessions, temporary } = held}
							{@const chat = threadChats.find((chat) => chat.id === chatId)}
							<Menu context items={[
								{ label: 'New Session…', onselect: () => { chooseThread(assistant.id, id); newSession(); } },
								...(closable(chat) ? [{ label: 'Close Chat', onselect: () => onclosechat(chat) }] : []),
								...(held.default ? [] : [{ label: 'Remove Thread…', onselect: () => remove(held) }])
							]}>
								{#snippet trigger(props)}
									<Tab
										{...props}
										identity={tabKey(assistantKey(assistant.id), chatId ?? id)}
										variant="agent"
										agent={chat?.agent ?? sessions.at(-1)?.key.agent ?? rigs().find(({ name }) => name === assistant.defaultRig)?.agent}
										dormant={!chat || chat.dormant}
										status={!chat || chat.dormant ? undefined : status(chat)}
										{...chat && marks?.get(chat.id)}
										label={temporary ? `${title} · Temporary` : title}
										active={id === thread?.id}
										onclick={() => chooseThread(assistant.id, id)}
									/>
								{/snippet}
							</Menu>
						{/each}
					</div>
					{#if startable}<IconButton label="New Thread" title="New Thread (Ctrl/Cmd+T)" onclick={newThread}><Plus /></IconButton>{/if}
				</div>
			{/if}
		{:else}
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
		{/if}
		<span class="fill"></span>
		{#if at !== 'tabs' && assistant}
			{@const integrations = assistant.proposals ?? 0}
			{@const knowledge = (assistant.identityProposals ?? 0) + (assistant.suggestions ?? 0)}
			{#if form() === 'phone'}
				{@const waiting = integrations + knowledge}
				<Counted count={waiting} title="{waiting} to review">
					<Menu items={[{ label: `What ${who} knows`, hint: knowledge ? `${knowledge} to review` : undefined, onselect: () => openMemory(assistant.id) }, { label: 'Integrations', hint: integrations ? `${integrations} to review` : undefined, onselect: () => openIntegrations(assistant.id) }, ...(assistant.project ? [] : [{ label: 'What Home can read', onselect: () => (choosing = true) }]), ...(thread && !thread.default ? [{ label: 'Remove Thread…', onselect: () => remove(thread) }] : []), { label: `Turn ${called} off…`, onselect: () => turnOff(assistant) }]}>
						{#snippet trigger(props)}
							<IconButton {...props} label={waiting ? `More for ${who}, ${waiting} to review` : `More for ${who}`}><DotsThree /></IconButton>
						{/snippet}
					</Menu>
				</Counted>
			{:else}
				<Counted count={knowledge} title="{knowledge} to review">
					<IconButton label={knowledge ? `What ${who} knows, ${knowledge} to review` : `What ${who} knows`} title="What {who} knows" aria-haspopup="dialog" onclick={() => openMemory(assistant.id)}><Brain /></IconButton>
				</Counted>
				<Counted count={integrations} title="{integrations} to review">
					<IconButton label={integrations ? `Integrations, ${integrations} to review` : 'Integrations'} title="Integrations" aria-haspopup="dialog" onclick={() => openIntegrations(assistant.id)}><PuzzlePiece /></IconButton>
				</Counted>
				{#if !assistant.project}<IconButton label="What Home can read" title="What Home can read" onclick={() => (choosing = true)}><Eye /></IconButton>{/if}
				<IconButton label="Turn {called} off…" title="Turn {called} off…" aria-haspopup="dialog" onclick={() => turnOff(assistant)}><Power /></IconButton>
			{/if}
		{/if}
		{#if form() === 'desktop' && at === 'tabs' && active && 'terminal' in active && views[active.id]}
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
			<IconButton label="Close Drawer" onclick={close}><X /></IconButton>
		{/if}
	</div>
	{#if onscreen && at === 'project' && thread?.target}
		{@const { project: id, path, lost } = thread.target}
		{@const name = labels.get(id) ?? basename(path, hostInfo())}
		<div class="target" role="group" aria-label="Target">
			{#if lost}
				<InlineWarning role="alert">{lost === 'replaced' ? `Something else is now at ${shortenHome(path, hostInfo())}` : `Nothing is left at ${shortenHome(path, hostInfo())}`}, so this Thread is paused.</InlineWarning>
				<Button size="sm" onclick={() => ontarget(thread)}>Choose target…</Button>
			{:else}
				<GitBranch aria-hidden="true" />
				<span class="works">Works in <strong>{name}</strong>{#if here && id !== project?.id}, while you’re in {here}{/if}</span>
				{#if form() === 'desktop'}<span class="path" title={path}>{shortenHome(path, hostInfo())}</span>{/if}
			{/if}
		</div>
	{/if}
	<div class="tabs">
		{#if onscreen && at === 'project' && !asked && locateError}
			<div class="start"><div class="pad"><InlineWarning role="alert">{locateError}</InlineWarning></div></div>
		{:else if onscreen && disabled}
			<div class="start" {@attach enter}>
				<div class="pad">
					<h2>{disabled.project ? `${who} assistant` : who} is turned off</h2>
					<p>It keeps its Threads, memories and integrations, but does nothing. Once you turn it on, paused Automations stay paused until you resume them, and you keep directing its Linked Chats.</p>
					<div class="turn"><Button variant="primary" disabled={turning} busy={turning} onclick={() => enable(disabled.id)}>Turn on</Button></div>
					{#if threadError}<div class="trust"><InlineWarning role="alert">{threadError}</InlineWarning></div>{/if}
				</div>
			</div>
		{:else if onscreen && (unset || missingRig)}
			<div class="start" {@attach enter}>
				<div class="pad">
					<h2>{at === 'project' ? `${who} assistant` : who}</h2>
					{#if missingRig}
						<p>The Rig “{missingRig}” is no longer configured. Choose the Rig new Threads start with.</p>
					{:else if at === 'project'}
						<p>One Assistant for this Project, shared by its local worktrees. It keeps its own memories and integrations, apart from Home’s, and each Thread works in one checkout. Choose its Rig; its Agent starts with your first message.</p>
						<div class="trust"><InlineWarning>Everyone with access to this Host can read and control it: each allowed Tailscale login and each user account on this computer.</InlineWarning></div>
					{:else}
						<p>One Assistant for {hostName() ?? 'this Host'}, shared by its Projects and Devices. Choose its Rig; its Agent starts with your first message.</p>
						<div class="trust"><InlineWarning>Everyone with access to this Host can read and control Home: each allowed Tailscale login and each user account on this computer.</InlineWarning></div>
					{/if}
					<LaunchpadCards items={assistantRigs} shown={assistantRigs.rigs.length} agents={toolkit()} {onrigs} {onsetup} />
					{#if threadError}<div class="trust"><InlineWarning role="alert">{threadError}</InlineWarning></div>{/if}
				</div>
			</div>
		{:else if onscreen && at !== 'tabs' && thread && !threadChat && openError}
			<div class="lost">
				<div class="start transcript" {@attach followEnd}>
					<div class="pad">
						<h2>{thread.title}</h2>
						{#if thread.sessions.length}
							{#key thread.id}
								{#await loadEarlierSessions() then { default: EarlierSessions }}<EarlierSessions {device} threadId={thread.id} sessions={thread.sessions} active />{/await}
							{/key}
						{/if}
					</div>
				</div>
				<div class="next">
					<InlineWarning role="alert">{openError}</InlineWarning>
					<Button onclick={() => openThread(thread.id)}>Try again</Button>
					<Button variant="primary" onclick={newSession}>New Session…</Button>
				</div>
			</div>
		{/if}
		{#each threadChats as chat (chat.id)}
			{@const shown = at !== 'tabs' && !missingRig && chat.id === threadChat?.id}
			{@render chatView(chat, onscreen && shown, open && shown)}
		{/each}
		{#if onscreen && at === 'tabs' && !active}
			<div class="start" {@attach enter}>
				<div class="pad">
					<h2>Drawer</h2>
					<p>{terminalPromoted() ? 'Chats and Terminals' : 'Chats'} that belong to no Project, for quick one-offs.{#if stranded} Open a Project on this Host to set up an Agent.{/if}</p>
					<LaunchpadCards {items} shown={4} agents={toolkit()} {onrigs} {onsetup} />
				</div>
			</div>
		{/if}
		{#each chats as chat (chat.id)}
			{@const shown = at === 'tabs' && chat.id === active?.id}
			{@render chatView(chat, onscreen && shown, open && shown)}
		{/each}
		{#if open || visited}
			{#each terminals as terminal (terminal.id)}
				{#await loadTerminalView() then { default: TerminalView }}
					<TerminalView
						bind:this={views[terminal.id]}
						{device}
						terminalId={terminal.id}
						pending={terminal.pending}
						active={at === 'tabs' && terminal.id === active?.id}
						displayed={open && at === 'tabs'}
						focused={open && at === 'tabs' && terminal.id === active?.id}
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

<Dialog bind:open={naming} dismissible={!creating} title="New Thread" description={at === 'project' ? `Name the conversation, so you can find it again. It will work in ${here}.` : 'Name the conversation, so you can find it again.'}>
	<form id="{formId}-thread" class="naming" onsubmit={createThread}>
		<TextField aria-label="Name" bind:value={threadName} disabled={creating} required maxlength={80} autocomplete="off" />
		<div class="kind"><span id="{formId}-kind">Temporary</span><Toggle aria-labelledby="{formId}-kind" aria-describedby="{formId}-about" bind:checked={temporary} disabled={creating} /></div>
		<p id="{formId}-about">{temporary ? `${who} keeps its personality and instructions, but gets none of your preferences, memories or earlier work and keeps nothing for later. You can’t change this once it’s created.` : `${who} remembers across ordinary Threads. Turn this on to keep a conversation out of that.`}</p>
		{#if temporary}<InlineWarning>The Agent still keeps its own record of the conversation, and so does your History.</InlineWarning>{/if}
		{#if threadError}<InlineWarning role="alert">{threadError}</InlineWarning>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={creating} onclick={() => (naming = false)}>Cancel</Button>
		<Button type="submit" form="{formId}-thread" variant="primary" disabled={creating || !threadName.trim()}>Create</Button>
	{/snippet}
</Dialog>

{#if renewing && assistant && thread}
	{#await loadNewSession() then { default: NewSession }}
		<NewSession bind:open={renewing} {divert} {device} {thread} chat={threadChat} defaultRig={assistant.defaultRig} />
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
		min-height: calc(var(--target-min) + 2 * var(--space-2));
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
		overflow-x: auto;
		scrollbar-width: none;
	}

	.fill {
		flex: 1;
	}

	.threads {
		display: contents;
	}

	.phone .strip:has(.threads) {
		flex-wrap: wrap;
	}

	.phone .threads {
		display: flex;
		flex: 1 0 100%;
		order: 1;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
		padding-bottom: var(--space-1);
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

	.target {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-1) var(--space-2);
		padding: var(--space-1) var(--space-4);
		border-bottom: var(--border-width) solid var(--border);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.target :global(svg) {
		flex: none;
	}

	.target > :global(.warning) {
		flex: 1 1 16rem;
	}

	.works {
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.works strong {
		color: var(--color-fg);
		font-weight: 600;
	}

	.path {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-align: end;
		text-overflow: ellipsis;
		white-space: nowrap;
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
