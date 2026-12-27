<script lang="ts">
	import { version } from '$app/env';
	import { OpenBrowser } from '#lib/browser.svelte.ts';
	import { OpenArtifact } from '#lib/open-artifact.svelte.ts';
	import { artifactOf, list as listArtifacts } from '#lib/artifacts.ts';
	import { assistants, chooseThread, currentThread, home, sourceOf, threadOf, threadTitle, updateAssistants } from '#lib/assistants.svelte.ts';
	import { integrationsView } from '#lib/integrations.svelte.ts';
	import { memoryView, updateMeaning } from '#lib/memory.svelte.ts';
	import { automationsView, openAutomations, updateAutomations } from '#lib/automations.svelte.ts';
	import { chatMarks, placeOf } from '#lib/attention.ts';
	import { same, subagents, unfinished } from '#lib/chat/agents.ts';
	import { clearMarkdownCache } from '#lib/chat/markdown-cache.ts';
	import { setHtmlPreview, type HtmlItem } from '#lib/chat/html.ts';
	import { landings } from '#lib/chat/landing.ts';
	import { earlierPage, latestPage, loadedFrom } from '#lib/chat/pages.ts';
	import { waits } from '#lib/chat/shells.ts';
	import MessageNav from '#lib/chat/MessageNav.svelte';
	import type ChatViewInstance from '#lib/chat/ChatView.svelte';
	import { edition, hostName, rigs, runsOn, type Rig } from '#lib/config.svelte.ts';
	import { previewThemes, themeBar } from '#lib/themes.svelte.ts';
	import {
		connect,
		deviceId,
		DRAWER,
		ownerKey,
		tabOf,
		type Attention,
		type Chat,
		type ChatSummary,
		type Epic,
		type FoundSession,
		type Item,
		type Project,
		type Reading,
		type ResetCredits,
		type ServerMessage,
		type Session,
		type Status,
		type Terminal
	} from '#lib/device.svelte.ts';
	import { LanguageServers } from '#lib/editor/lsp.svelte.ts';
	import { heldBy, OpenEpic } from '#lib/epics.svelte.ts';
	import { comparing, documentKind, image, invalidate, listing, mediaKind, OpenConfig, OpenDiff, OpenFile, OpenChanges, type Against, type Cursor, type Reviewing, type Selection } from '#lib/files.svelte.ts';
	import { form } from '#lib/form.ts';
	import { deleteWorktree, status, type Change, type DeletionWarning, type Losses, type Git, type Trunk, type Update } from '#lib/git.ts';
	import type { PrReview } from '#lib/pr-reviews.ts';
	import { supports } from '#lib/host-features.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import WorkAgents from '#lib/shell/WorkAgents.svelte';
	import WelcomeMark from '#lib/shell/WelcomeMark.svelte';
	import { loadToolkit, ready, settingUp, toolkit, trackUpdate, updateToolkit } from '#lib/toolkit.svelte.ts';
	import { documentLabels, projectRelative } from '#lib/paths.ts';
	import { capture, putLayout, restore, saveLayout, sendClosing } from '#lib/layout.ts';
	import { afterPaint, warm, warmUp } from '#lib/paint.svelte.ts';
	import { closePanel, closePhonePeek, initializePhone, openPanel, openPhonePeek, panel as phonePanel, phonePeek } from '#lib/phone.svelte.ts';
	import { labels, worktrees } from '#lib/projects.ts';
	import { finePointer, listDensity, projectPlacement, sidebarPosition, tabPlacement } from '#lib/sidebar.svelte.ts';
	import AttentionList from '#lib/shell/AttentionList.svelte';
	import { nextAttention } from '#lib/shell/attention-list.ts';
	import HistoryButton from '#lib/shell/HistoryButton.svelte';
	import SchemeToggle from '#lib/shell/SchemeToggle.svelte';
	import Settings from '#lib/shell/Settings.svelte';
	import { openSettings, settingsState } from '#lib/shell/settings-state.svelte.ts';
	import { cloudRecovery } from '#lib/cloud-recovery.svelte.ts';
	import { running } from '#lib/shell/close-terminal.ts';
	import type { Stopped } from '#lib/shell/Stopping.svelte';
	import Drawer from '#lib/shell/Drawer.svelte';
	import Home from '#lib/shell/Home.svelte';
	import HomeSidebar from '#lib/shell/HomeSidebar.svelte';
	import LazyTab from '#lib/shell/LazyTab.svelte';
	import FileView, { loadEditor } from '#lib/shell/FileView.svelte';
	import Launchpad from '#lib/shell/Launchpad.svelte';
	import {
		loadArtifactView,
		loadBrowser,
		loadChatFinder,
		loadChatView,
		loadCloseTerminal,
		loadEpicView,
		loadHtml,
		loadMoveToProject,
		loadNewWorktree,
		loadAutomations,
		loadIntegrations, loadMemory,
		loadPalette,
		loadPicker,
		loadProjectIconPicker,
		loadStopping,
		loadTerminalView,
		loadThemeBar
	} from '#lib/shell/lazy.ts';
	import NewTab from '#lib/shell/NewTab.svelte';
	import ProjectIcon from '#lib/shell/ProjectIcon.svelte';
	import Leader from '#lib/shell/Leader.svelte';
	import { menuItems, RECENT, tabItems } from '#lib/shell/new-tab.ts';
	import type { Searching } from '#lib/shell/session-search.svelte.ts';
	import type { Action, Scope } from '#lib/shell/Palette.svelte';
	import Rail from '#lib/shell/Rail.svelte';
	import RailTab from '#lib/shell/RailTab.svelte';
	import Rename from '#lib/shell/Rename.svelte';
	import Sidebar, { savedSection, type Section } from '#lib/shell/Sidebar.svelte';
	import SnapshotStatus from '#lib/shell/SnapshotStatus.svelte';
	import NewEntry from '#lib/shell/NewEntry.svelte';
	import Usage from '#lib/shell/Usage.svelte';
	import { assistantKey, assistantOf, HOME, outsideProject, projectOf } from '#lib/owner.ts';
	import { openedFirst, tabKey } from '#lib/tabs.ts';
	import { arrange, neighbor, type Side, type Split } from '#lib/split.ts';
	import { scrolls, settleInto, swipe } from '#lib/swipe.ts';
	import Button from '#lib/ui/Button.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import FloatingBar from '#lib/ui/FloatingBar.svelte';
	import Counted from '#lib/ui/Counted.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Sheet from '#lib/ui/Sheet.svelte';
	import Tab from '#lib/ui/Tab.svelte';
	import TooltipGroup from '#lib/ui/TooltipGroup.svelte';
	import { onMount, tick, untrack, type ComponentProps, type Snippet } from 'svelte';
	import { SvelteMap, SvelteSet } from 'svelte/reactivity';
	import Alarm from '~icons/ph/alarm';
	import Folders from '~icons/ph/folders';
	import FilePlus from '~icons/ph/file-plus';
	import PlusCircle from '~icons/ph/plus-circle';
	import Plus from '~icons/ph/plus';
	import Power from '~icons/ph/power';
	import SidebarSimple from '~icons/ph/sidebar-simple';
	import SlidersHorizontal from '~icons/ph/sliders-horizontal';
	import Swatches from '~icons/ph/swatches';
	import TerminalWindow from '~icons/ph/terminal-window';
	import Tray from '~icons/ph/tray';
	import X from '~icons/ph/x';
	import WifiSlash from '~icons/ph/wifi-slash';

	const restored = restore();
	const device = connect();
	let projects = $state<Project[]>([]);
	let terminals = $state<Record<string, Terminal[]>>({});
	let chats = $state<Record<string, Chat[]>>({});
	const EMPTY_ITEMS: Item[] = [];
	class ChatBox {
		items = $state.raw<Item[]>(EMPTY_ITEMS);
	}
	const chatBoxes = new SvelteMap<string, ChatBox>();
	function chatBox(chatId: string): ChatBox {
		let box = chatBoxes.get(chatId);
		if (!box) chatBoxes.set(chatId, (box = new ChatBox()));
		return box;
	}
	function itemsOf(chatId: string): Item[] {
		return chatBoxes.get(chatId)?.items ?? EMPTY_ITEMS;
	}
	let subagentStatuses = $state.raw<Partial<Record<string, Status>>>({});
	function syncSubagentStatus(chatId: string, items?: Item[]) {
		const status = items ? unfinished(items) : undefined;
		if (subagentStatuses[chatId] === status) return;
		const next = { ...subagentStatuses };
		if (status) next[chatId] = status;
		else delete next[chatId];
		subagentStatuses = next;
	}
	let pendingAppends = new Map<string, Map<number, string>>();
	let appendFrame = 0;
	function applyAppends(chatId: string, queued: Map<number, string>) {
		const box = chatBoxes.get(chatId);
		const current = box?.items;
		if (!box || !current?.length) return;
		let items: Item[] | undefined;
		for (const [index, delta] of queued) {
			const item = current[index];
			if (item?.kind === 'text') {
				items ??= current.slice();
				items[index] = { ...item, text: item.text + delta };
			} else if (item?.kind === 'command') {
				items ??= current.slice();
				items[index] = { ...item, output: item.output + delta };
			}
		}
		if (items) box.items = items;
	}
	function flushAppends(only?: string) {
		if (!pendingAppends.size) return;
		if (only !== undefined) {
			const queued = pendingAppends.get(only);
			if (!queued) return;
			pendingAppends.delete(only);
			applyAppends(only, queued);
			if (!pendingAppends.size && appendFrame) {
				cancelAnimationFrame(appendFrame);
				appendFrame = 0;
			}
			return;
		}
		if (appendFrame) {
			cancelAnimationFrame(appendFrame);
			appendFrame = 0;
		}
		const batch = pendingAppends;
		pendingAppends = new Map();
		for (const [chatId, queued] of batch) applyAppends(chatId, queued);
	}
	function dropChatItems(chatId: string): boolean {
		pendingAppends.delete(chatId);
		syncSubagentStatus(chatId, undefined);
		const box = chatBoxes.get(chatId);
		if (!box) return false;
		const had = box.items.length > 0;
		box.items = EMPTY_ITEMS;
		chatBoxes.delete(chatId);
		return had;
	}
	let transcripts = $state<Record<string, HTMLElement | null>>({});
	const chatViews: Record<string, ChatViewInstance> = {};
	let htmlPreview = $state<{ item: HtmlItem; onerror?: (message: string) => void }>();
	let htmlDialog = $state<HTMLDialogElement>();
	setHtmlPreview((item, onerror) => htmlPreview = { item, onerror });
	let openSubagents = $state<Record<string, string[]>>({});
	let sessions = $state<Record<string, Session[]>>({});
	let readingSessions = $state<Record<string, boolean>>({});
	let searchable = $state(false);
	let openError = $state<string>();
	let movedTo = $state<{ id: string; label: string }>();
	$effect(() => {
		if (!movedTo) return;
		const timer = setTimeout(() => (movedTo = undefined), 5000);
		return () => clearTimeout(timer);
	});
	let terminalError = $state<string>();
	let terminalNotice = $state(false);
	let attentionList = $state<Attention[]>([]);
	/** The Chat a Peek shows, which counts as viewed like a shown Tab. */
	let peeked = $state<ChatSummary>();
	let usage = $state<Reading[]>([]);
	let codexResets = $state<ResetCredits | null>(null);
	let trunks = $state.raw<Record<string, Trunk>>({});
	let update = $state.raw<Update>();
	let visible = $state(document.visibilityState === 'visible');
	let files = $state<Record<string, OpenFile[]>>(restored.files);
	let browsers = $state<Record<string, OpenBrowser[]>>(restored.browsers);
	let openArtifacts = $state<Record<string, OpenArtifact[]>>(restored.openArtifacts);
	/** The Artifacts, by Artifact id, already opened beside the Chat that made them. */
	const offered = new Set<string>();
	/** The Chat seen changing each Artifact, by Artifact id. */
	const changers = new Map<string, string>();
	/** The Chats in a turn by their `chat.status`, which stays in order with their items where a Chat list can run ahead of them. */
	const turning = new Set<string>();
	let epicTabs = $state<Record<string, OpenEpic[]>>(restored.epics);
	let epics = $state.raw<Record<string, Epic[]>>({});
	const subscribed = new Set<string>();
	const git = new SvelteMap<string, Git>();
	const staleGit = new SvelteSet<string>();
	const fetchingGit = new Map<string, AbortController>();
	let chosen = $state(restored.chosen);
	let chosenTabs = $state<Record<string, string>>(restored.chosenTabs);
	const KEEP_RECENT = 2;
	let recentTabs = $state.raw<string[]>([]);
	function remember(list: string[], id: string, limit: number): { next: string[]; evicted: string[] } {
		if (list[0] === id) return { next: list, evicted: [] };
		const merged = [id, ...list.filter((other) => other !== id)];
		return { next: merged.slice(0, limit), evicted: merged.slice(limit) };
	}
	/** A closed worktree's selected Chat, which its parent selects once it lists it. */
	let adopting: { projectId: string; tabId: string } | undefined;
	let splits = $state<Record<string, Split>>(restored.splits);
	let dragging = $state<{ id: string; x: number; y: number; moved: boolean; over?: Side; dismiss?: () => void }>();
	let dragged = false;
	let main: HTMLElement;
	let sidebar = $state(restored.sidebar?.open ?? form() === 'desktop');
	let handoff = false;
	let section = $state<Section>(savedSection(restored.sidebar?.section));
	let creator: NewEntry;
	let sidebarView = $state<Sidebar>();
	let rail = $state(restored.rail?.open ?? false);
	let folded = $state(restored.rail?.folded ?? []);
	const markdownModes = $state({ stampede: restored.markdownMode, work: restored.workMarkdownMode });
	let documentTheme = $state(restored.documentTheme);
	let comparisons = $state<Record<string, Selection | Reviewing>>(restored.compare);
	const plainComparisons: Record<string, Selection> = {};
	for (const [projectId, chosen] of Object.entries(restored.compare)) if ('target' in chosen) plainComparisons[projectId] = chosen;
	let prReviews = $state.raw<Record<string, PrReview[]>>({});
	let closing = $state<OpenFile>();
	let closingProject = $state<string>();
	let closingChat = $state<Chat>();
	let closingTerminal = $state<Terminal>();
	let deletion = $state<{ projectId: string; warning?: DeletionWarning; changed?: boolean; error?: string }>();
	let deleting = $state(false);
	const closingTicket = $derived(closingChat && heldBy(epics[ownerKey(closingChat)] ?? [], closingChat.id));
	const closingWork = $derived(closingChat && { working: 'Its Agent is working. ', waiting: 'Its Agent is waiting on you. ', background: '', done: '' }[chatStatus(closingChat)]);
	let picking = $state(false);
	let iconProject = $state<Project>();
	let branching = $state<Project>();
	let creatingWorktree = $state(false);
	let palette = $state<Scope | 'history'>();
	let paletteWide = $state(false);
	let tabTarget = $state<string>();
	let afterPalette: (() => void) | undefined;
	let unfocused = $state(false);
	let listed = $state(false);
	let skippedSetup = $state(false);
	const work = $derived(hostInfo().edition === 'work');
	const connected = $derived(toolkit()?.some((entry) => entry.work && ready(entry)));
	let preparingHome = $state(false);
	const panel = $derived(preparingHome ? undefined : phonePanel());
	let pull = $state(0);
	let starting = $state(false);
	let drawer = $state<Drawer>();
	let homeView = $state<Home>();
	let homeSelected = $state(sessionStorage.getItem('stampede-home-selected') === 'true');
	const assistant = $derived(home());
	const atHome = $derived(listed && (homeSelected || (!projects.length && !!assistant)));
	const thread = $derived(assistant && currentThread(assistant));
	const homeShown = $derived(homeView?.shownChat());
	$effect(() => {
		sessionStorage.setItem('stampede-home-selected', String(homeSelected));
	});
	let renameOwner = $state('');
	let renamer = $state<Rename>();
	let drawerOpen = $state(false);
	let movingDrawerChat = $state<string>();
	let settle: ((opened: { projectId?: string; error?: string }) => void) | undefined;
	let updateAvailable = $state(false);
	const showReload = $derived(updateAvailable && device.connection !== 'reconnecting' && !movedTo);
	let runningVersion = $state<{ version: string; released: boolean; bundled?: boolean }>();
	const dirty = $derived(Object.values(files).flat().some((file) => file.dirty));
	const servers = new LanguageServers(
		device,
		(projectId) => projects.find((project) => project.id === projectId)?.path,
		(projectId, path) => openFile(projectId, path)
	);

	const projectLabels = $derived(labels(projects));
	const ownProjects = $derived(projects.filter((project) => !project.worktree));
	const roots = $derived(new Set(projects.filter((project) => git.get(project.id)?.isRoot).map((project) => project.id)));
	const allChats = $derived(Object.values(chats).flat());
	const drawerChats = $derived(chats[DRAWER] ?? []);
	const threadChats = $derived(assistants().flatMap(({ id }) => chats[assistantKey(id)] ?? []));
	const attentionChats = $derived([
		...projects.flatMap(({ id }) => chats[id] ?? []),
		...threadChats.map((chat) => {
			const held = threadOf(chat.id);
			return held ? { ...chat, title: threadTitle(held) } : chat;
		}),
		...drawerChats
	]);
	const working = $derived(
		new Set([
			...projects.filter((project) => chats[project.id]?.some((chat) => chatStatus(chat) === 'working')).map((project) => project.worktree?.parent ?? project.id),
			...(threadChats.some((chat) => chatStatus(chat) === 'working') ? [HOME] : [])
		])
	);
	const background = $derived(
		new Set([
			...projects.filter((project) => chats[project.id]?.some((chat) => chatStatus(chat) === 'background')).map((project) => project.worktree?.parent ?? project.id),
			...(threadChats.some((chat) => chatStatus(chat) === 'background') ? [HOME] : [])
		])
	);
	const needs = $derived(attentionList.reduce((map, item) => {
		const key = item.assistantId && !item.projectId ? HOME : placeOf(item);
		return map.set(key, (map.get(key) ?? 0) + 1);
	}, new Map<string, number>()));
	const waitingChats = $derived(new Set(attentionList.flatMap((item) => ('chatId' in item ? [item.chatId] : []))));
	const resumed = $derived(new Set(allChats.filter((chat) => chat.status === 'working').map((chat) => chat.id)));
	// A Chat's status reaches a Device before its attention does, so a resumed Chat drops its mark at once.
	const marks = $derived(chatMarks(attentionList.filter((item) => !('chatId' in item && resumed.has(item.chatId)))));
	const nested = $derived(worktrees(projects, epics, attentionChats, chatStatus, needs));
	const focused = $derived(atHome ? undefined : projects.find((project) => project.id === chosen) ?? projects[0]);
	const hasSidebar = $derived(atHome ? !!assistant : !!focused);
	function otherTabs(id: string) {
		const browser = supports(hostInfo(), 'dev-browser') ? browsers[id] ?? [] : [];
		return [...(terminals[id] ?? []), ...browser, ...(openArtifacts[id] ?? []), ...(epicTabs[id] ?? []), ...(files[id] ?? [])];
	}

	function projectTabs(id: string) {
		return new Map([...(chats[id] ?? []), ...otherTabs(id)].map((tab) => [tab.id, tab]));
	}

	const chatTabs = $derived((focused && chats[focused.id]) || []);
	afterPaint(() => { if (chatTabs.length) void loadChatView(); });
	const fileTabs = $derived((focused && files[focused.id]) || []);
	const fileLabel = $derived(work ? documentLabels(fileTabs) : undefined);
	const openEpics = $derived((focused && epicTabs[focused.id]) || []);
	const chatIds = $derived(new Set(chatTabs.map((chat) => chat.id)));
	const openTabs = $derived(focused ? projectTabs(focused.id) : new Map<string, ProjectTab>());
	const tabIds = $derived([...openTabs.keys()]);
	function closingIds(tabs: Iterable<ProjectTab>) {
		return new Set([...tabs].filter((tab) => 'state' in tab ? tab.state === 'closing' : 'closing' in tab && tab.closing).map(({ id }) => id));
	}
	const closingTabs = $derived(closingIds(openTabs.values()));
	const activeTab = $derived.by(() => {
		const tabId = chosenTabs[focused?.id ?? ''];
		const open = (id: string) => !closingTabs.has(id);
		return tabIds.find((id) => id === tabId && open(id)) ?? tabIds.findLast(open);
	});
	const shownTab = $derived(atHome && assistant && thread ? tabKey(assistantKey(assistant.id), thread.chatId ?? thread.id) : focused && activeTab ? tabKey(focused.id, activeTab) : undefined);
	const activeDiff = $derived.by(() => {
		const open = fileTabs.find((file) => file.id === activeTab);
		return open instanceof OpenDiff ? open : undefined;
	});
	const whole = $derived({ tabs: tabIds, active: activeTab });
	const layout = $derived(focused && arrange(splits[focused.id], tabIds, activeTab, closingTabs, chatIds));
	const side: Side = $derived(layout && layout.right.active === activeTab ? 'right' : 'left');
	const split = $derived(form() === 'desktop' ? layout : undefined);
	const groups = $derived(split ? [split.left, split.right] : [whole]);
	const phone = $derived(form() === 'phone');
	const placement = $derived(projectPlacement());
	const railActions = $derived(placement.railActions);
	const actions = $derived(atHome
		? assistant && tabPlacement.chats === 'rail' ? homeActions : undefined
		: railActions && focused ? projectActions : undefined);
	const strips = $derived(groups.map((group, index) => ({
		index, active: group.active, tabs: railActions ? placement.strip(group.tabs, chatIds) : group.tabs
	})).filter(({ tabs }) => !railActions || tabs.length));
	const uneven = $derived(!!split && strips.length === 1);
	const backgroundTabs = $derived(new Map(projects.filter(({ id }) => id !== focused?.id).map(({ id }) => {
		const tabs = placement.rail.others ? otherTabs(id) : [];
		return [id, new Map(tabs.map((tab) => [tab.id, tab]))];
	})));
	const railTabs = $derived({
		focused: focused?.id, groups, side, ...placement.rail,
		otherIds: (id: string) => [...(backgroundTabs.get(id)?.keys() ?? [])],
		entry: (owner: string, id: string) => {
			if (assistant && owner === assistantKey(assistant.id)) {
				const held = assistant.threads.find((held) => held.chatId === id || held.id === id);
				return held && homeView?.entry(assistant, held);
			}
			const tab = owner === focused?.id ? openTabs.get(id) : backgroundTabs.get(owner)?.get(id) ?? chats[owner]?.find((chat) => chat.id === id);
			return tab && tabEntry(owner, tab);
		},
		grab
	});
	const foreground = $derived(visible && !(phone && (drawerOpen || preparingHome || panel === 'projects')));
	const drawerShown = $derived(visible ? drawer?.shownChat() : undefined);
	const shownChats = $derived(foreground ? homeShown ? [homeShown] : chatTabs.filter((chat) => showing(chat.id)).map((chat) => chat.id) : []);
	const shownEpics = $derived(foreground ? openEpics.filter((epic) => showing(epic.id)).map((epic) => epic.slug) : []);
	const label = $derived(atHome ? 'Home' : focused && projectLabels.get(focused.id));
	const gitShown = $derived([...(focused ? [focused.id] : []), ...Object.keys(files).filter((projectId) => files[projectId].length)]);
	const tabActions: Action[] = $derived.by(() => {
		const items = tabTarget === DRAWER ? (drawer?.menu() ?? []) : tabTarget ? menuItems(newTab(tabTarget)) : [];
		return items.flatMap((entry) => {
			const group = 'heading' in entry ? entry.heading : 'Tabs';
			const items = 'items' in entry ? entry.items : [entry];
			return items.map((item) => ({
				...item,
				group,
				run: () => {
					afterPalette = item.onselect;
					palette = undefined;
				}
			}));
		});
	});
	const adjacent = $derived(rail && sidebar && hasSidebar && sidebarPosition.side === 'left');
	const focusedGit = $derived(focused && git.get(focused.id));
	const deviceLayout = $derived(
		capture({
			chosen,
			terminals,
			chats,
			files,
			browsers,
			openArtifacts,
			epics: epicTabs,
			chosenTabs,
			splits,
			sidebar: { open: sidebar, section },
			rail: { open: rail, folded },
			markdownMode: markdownModes.stampede,
			workMarkdownMode: markdownModes.work,
			documentTheme,
			compare: comparisons
		})
	);

	$effect(view);
	$effect(() => {
		const visibleIds = [
			...(focused ? (split ? [split.left.active, split.right.active].filter((id): id is string => !!id) : activeTab ? [activeTab] : []) : []),
			...(homeShown ? [homeShown] : []),
			...(drawerShown ? [drawerShown] : [])
		];
		if (!visibleIds.length) return;
		untrack(() => {
			let list = recentTabs;
			const evicted: string[] = [];
			for (const id of visibleIds) {
				const res = remember(list, id, Math.max(KEEP_RECENT, visibleIds.length));
				list = res.next;
				evicted.push(...res.evicted);
			}
			if (list !== recentTabs) {
				recentTabs = list;
				let dropped = false;
				for (const oldId of evicted) {
					const old = allChats.find((chat) => chat.id === oldId);
					if (old && !showing(oldId) && homeShown !== oldId && drawerShown !== oldId && peeked?.id !== oldId && !old.running?.some(({ kind }) => kind === 'subagent') && !chatViews[oldId]?.hasTransientState()) {
						if (dropChatItems(oldId)) dropped = true;
					}
				}
				if (dropped) clearMarkdownCache();
			}
		});
	});
	$effect(() => saveLayout(deviceLayout));
	$effect(() => {
		if (!visible) return;
		if (!warm() && shownChats.length) {
			const ids = [...gitShown];
			afterPaint(() => {
				for (const projectId of ids) freshen(projectId);
			});
			return;
		}
		for (const projectId of gitShown) freshen(projectId);
	});

	const query = new URLSearchParams(location.search);
	const install = query.get('install');
	const suggestInstall = (install === 'chrome' || install === 'browser')
		&& !matchMedia('(display-mode: standalone)').matches && !localStorage.getItem('stampede-install-dismissed');
	const [queryProject, queryTab] = [query.get('project'), query.get('tab')];
	let querySource = query.get('source');
	const launching = sessionStorage.getItem('launched') !== deviceId();
	sessionStorage.setItem('launched', deviceId());
	let phoneReady = false;
	let pendingThread = queryProject && outsideProject(queryProject) ? queryTab : null;
	if (!pendingThread && queryProject && queryTab) attend(queryProject, queryTab);

	onMount(() => {
		// Restoring Tabs can fail after mount. Keep the guard until they've had time to render.
		const stable = sessionStorage.getItem('reloadAfterError') ? setTimeout(() => sessionStorage.removeItem('reloadAfterError'), 10_000) : undefined;
		if (!queryProject && queryTab) attend(DRAWER, queryTab);
		const unlisten = device.listen({ message: (heard) => message(heard) });
		const notified = ({ data }: MessageEvent<Attention>) => attend(placeOf(data), tabOf(data));
		navigator.serviceWorker?.addEventListener('message', notified);
		return () => {
			if (appendFrame) cancelAnimationFrame(appendFrame);
			clearTimeout(stable);
			unlisten();
			navigator.serviceWorker?.removeEventListener('message', notified);
			device.close();
		};
	});

	function addChat(owner: string, chat: Chat) {
		const owned = chats[owner] ?? [];
		if (!owned.some(({ id }) => id === chat.id)) chats[owner] = [...owned, chat].sort(openedFirst);
	}

	function afterMove(from: string | undefined, chat: Chat) {
		const owner = ownerKey(chat);
		if (!from || from === owner || outsideProject(from) || outsideProject(owner)) return;
		if (focused?.id === from && activeTab === chat.id && !drawerOpen) return () => attend(owner, chat.id);
		if (showing(chat.id) || movedTo?.id === chat.id) {
			return () => { movedTo = { id: chat.id, label: projectLabels.get(owner) ?? chat.cwd ?? owner }; };
		}
	}

	function message(message: ServerMessage) {
		servers.message(message);
		switch (message.type) {
			case 'hello': {
				const previous = new Map(allChats.map((chat) => [chat.id, ownerKey(chat)]));
				const moves = message.chats.map((chat) => afterMove(previous.get(chat.id), chat));
				readingSessions = {};
				const owned: Record<string, Terminal[]> = Object.fromEntries(projects.map(({ id }) => [id, []]));
				for (const terminal of message.terminals) {
					const projectId = projectOf(terminal);
					if (projectId) (owned[projectId] ??= []).push(terminal);
				}
				terminals = owned;
				const chatsOwned: Record<string, Chat[]> = {};
				for (const chat of message.chats.toSorted(openedFirst)) {
					(chatsOwned[ownerKey(chat)] ??= []).push(chat);
					if (chat.status === 'working') turning.add(chat.id);
					else turning.delete(chat.id);
				}
				chats = chatsOwned;
				updateAssistants(message.assistants ?? [], message.disabledAssistants, message.projectLinks);
				if (message.automations) updateAutomations(message.automations);
				for (const project of projects) {
					invalidate(project.id);
					staleGit.add(project.id);
				}
				for (const apply of moves) apply?.();
				view();
				afterPaint(() => void loadToolkit());
				runningVersion = { version: message.version, released: message.released, bundled: message.bundled };
				updateAvailable = (message.buildId ?? message.version) !== version;
				cloudRecovery.current = message.cloudRecovery ?? null;
				terminalNotice = message.terminalNotice ?? false;
				subscribed.clear();
				if (message.projects) applyProjects(message.projects);
				else device.send({ type: 'projects.list' });
				break;
			}
			case 'assistants.changed':
				updateAssistants(message.assistants, message.disabled, message.projectLinks);
				break;
			case 'automations.changed':
				updateAutomations(message.listed);
				break;
			case 'attention.changed':
				attentionList = message.items;
				break;
			case 'cloud.recovery':
				cloudRecovery.current = message.recovery;
				break;
			case 'terminal.notice':
				terminalNotice = message.due;
				break;
			case 'meaning.changed':
				updateMeaning(message.meaning);
				break;
			case 'usage.changed':
				usage = message.readings;
				codexResets = message.codexResets ?? null;
				break;
			case 'terminals.changed':
				if (message.projectId) {
					const previous = terminals[message.projectId] ?? [];
					const staged = message.terminals.find((terminal) => terminal.pending && !previous.some(({ id }) => id === terminal.id));
					terminals[message.projectId] = message.terminals;
					if (staged) {
						place(message.projectId, staged.id);
						choose(message.projectId, staged.id);
						if (message.projectId === focused?.id) closePanel();
					}
				}
				break;
			case 'terminal.created': {
				const { id } = message.terminal;
				const projectId = projectOf(message.terminal);
				if (projectId) {
					terminals[projectId] ??= [];
					const owned = terminals[projectId];
					if (!owned.some((terminal) => terminal.id === id)) owned.push(message.terminal);
					place(projectId, id);
					choose(projectId, id);
					if (projectId === focused?.id) closePanel();
				} else if (message.terminal.owner === 'drawer') {
					closePanel();
					void drawer?.show(id);
				}
				break;
			}
			case 'terminal.create.error':
				terminalError = message.error;
				break;
			case 'host.changed':
				void loadToolkit();
				break;
			case 'toolkit.changed':
				updateToolkit(message.agents);
				break;
			case 'chats.changed': {
				const owner = message.projectId ?? (message.assistantId ? assistantKey(message.assistantId) : DRAWER);
				const selected = activeTab;
				if (selected && focused?.worktree?.parent === owner && message.chats.some(({ id }) => id === selected)) {
					chosenTabs[owner] = selected;
				}
				if (adopting?.projectId === owner) {
					const { tabId } = adopting;
					if (message.chats.some(({ id }) => id === tabId)) chosenTabs[owner] = tabId;
					adopting = undefined;
				}
				const listed = (chat: Chat) => message.chats.some(({ id }) => id === chat.id);
				const gone = (chats[owner] ?? []).filter((chat) => !listed(chat));
				for (const projectId in chats) {
					if (projectId !== owner && chats[projectId].some(listed)) chats[projectId] = chats[projectId].filter((chat) => !listed(chat));
				}
				chats[owner] = message.chats.toSorted(openedFirst);
				let dropped = false;
				for (const chat of gone) {
					if (Object.values(chats).flat().some(({ id }) => id === chat.id)) continue;
					if (dropChatItems(chat.id)) dropped = true;
					delete openSubagents[chat.id];
				}
				if (dropped) clearMarkdownCache();
				break;
			}
			case 'chat.status':
				flushAppends(message.chatId);
				for (const chat of Object.values(chats).flat()) {
					if (chat.id === message.chatId) {
						chat.status = message.status;
						chat.statusSince = message.since;
					}
				}
				if (message.status === 'working') turning.add(message.chatId);
				else if (message.status === 'done') turning.delete(message.chatId);
				break;
			case 'chat.background':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id !== message.chatId) continue;
					chat.background = message.background;
					chat.running = message.running;
				}
				break;
			case 'chat.compute':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id === message.chatId) chat.compute = message.jobs;
				}
				break;
			case 'chat.activity':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id === message.chatId) chat.activity = message.activity;
				}
				break;
			case 'chat.items': {
				pendingAppends.delete(message.chatId);
				const box = chatBox(message.chatId);
				const items = (box.items = latestPage(message, box.items));
				syncSubagentStatus(message.chatId, items);
				const opened = openSubagents[message.chatId];
				const elided = items.some((item) => item.kind === 'subagent' && item.id === opened?.[0] && item.elided);
				if (opened && !elided && !subagents(items).some(({ path }) => same(path, opened))) delete openSubagents[message.chatId];
				break;
			}
			case 'chat.earlier': {
				flushAppends(message.chatId);
				const box = chatBoxes.get(message.chatId);
				if (!box) break;
				box.items = earlierPage(message, box.items);
				syncSubagentStatus(message.chatId, box.items);
				break;
			}
			case 'chat.item': {
				flushAppends(message.chatId);
				const box = chatBoxes.get(message.chatId);
				// An item already in flight when its Chat was evicted has no transcript to join.
				if (!box) break;
				const current = box.items;
				const before = current[message.index];
				const items = current.length ? current.slice() : [];
				items[message.index] = message.item;
				box.items = items;
				if (before?.kind === 'subagent' || message.item.kind === 'subagent') syncSubagentStatus(message.chatId, items);
				if (!before && message.item.kind === 'user') {
					for (const chat of Object.values(chats).flat()) {
						if (chat.id === message.chatId && chat.unread?.length) chat.unread = chat.unread.slice(1);
					}
				}
				follow(message.chatId, message.index, before, message.item);
				break;
			}
			case 'chat.append': {
				let queued = pendingAppends.get(message.chatId);
				if (!queued) pendingAppends.set(message.chatId, (queued = new Map()));
				queued.set(message.index, (queued.get(message.index) ?? '') + message.text);
				if (!appendFrame) appendFrame = requestAnimationFrame(() => flushAppends());
				break;
			}
			case 'chat.meters':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id !== message.chatId) continue;
					chat.context = message.context;
					chat.tokens = message.tokens;
				}
				break;
			case 'chat.todos':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id === message.chatId) chat.todos = message.todos;
				}
				break;
			case 'chat.queued':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id === message.chatId) {
						chat.queued = message.queued;
						chat.queueRevision = message.revision;
					}
				}
				break;
			case 'chat.unread':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id === message.chatId) chat.unread = message.unread;
				}
				break;
			case 'chat.sent':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id !== message.chatId || chat.dormant || (message.queue && chat.status !== 'done')) continue;
					chat.unread = [...(chat.unread ?? []), { text: message.text, images: message.images }];
				}
				break;
			case 'chat.settings':
				for (const chat of Object.values(chats).flat()) {
					if (chat.id === message.chatId) {
						chat.settings = message.settings;
						chat.settingChanges = message.settingChanges;
					}
				}
				break;
			case 'chat.created': {
				const owner = ownerKey(message.chat);
				if (message.opened) landings.add(message.chat.id);
				addChat(owner, message.chat);
				if (outsideProject(owner)) {
					attend(owner, message.chat.id);
					break;
				}
				if (message.opened) focus(owner);
				place(owner, message.chat.id);
				choose(owner, message.chat.id);
				if (owner === focused?.id) closePanel();
				break;
			}
			case 'chat.relocated': {
				const { from, chat } = message;
				const apply = afterMove(from, chat);
				for (const id in chats) {
					if (chats[id].some((item) => item.id === chat.id)) chats[id] = chats[id].filter((item) => item.id !== chat.id);
				}
				addChat(ownerKey(chat), chat);
				apply?.();
				break;
			}
			case 'chat.moved': {
				if (movingDrawerChat === message.chatId) {
					movingDrawerChat = undefined;
					drawerOpen = false;
				}
				const owner = ownerKey(message.chat);
				addChat(owner, message.chat);
				focus(owner);
				choose(owner, message.chat.id);
				break;
			}
			case 'chat.open.error':
				openError = message.error;
				break;
			case 'sessions.listed':
				if (message.requestId) break;
				sessions[message.projectId] = message.sessions;
				readingSessions[message.projectId] = false;
				searchable = message.coverage.total + message.coverage.ended > 0;
				break;
			case 'terminal.title':
				for (const terminal of Object.values(terminals).flat()) {
					if (terminal.id === message.terminalId) terminal.label = message.label;
				}
				break;
			case 'projects.changed':
				applyProjects(message.projects);
				break;
			case 'git.changed':
				staleGit.add(message.projectId);
				break;
			case 'origin.changed':
				trunks = message.trunks;
				update = message.update;
				trackUpdate(update);
				break;
			case 'pr-reviews.changed':
				prReviews = { ...prReviews, [message.projectId]: message.reviews };
				break;
			case 'epics.changed':
				closeArchived(message.projectId, message.epics);
				epics = { ...epics, [message.projectId]: message.epics };
				break;
			case 'epic.changed': {
				const { epic } = message;
				closeArchived(message.projectId, [epic]);
				const listed = epics[message.projectId] ?? [];
				const index = listed.findIndex((other) => other.slug >= epic.slug);
				const updated = listed[index]?.slug === epic.slug ? listed.with(index, epic) : listed.toSpliced(index === -1 ? listed.length : index, 0, epic);
				epics = { ...epics, [message.projectId]: updated };
				break;
			}
			case 'ticket.started':
			case 'ticket.error':
				for (const open of epicTabs[message.projectId] ?? []) {
					if (open.slug === message.epic) open.settle(message.ticket, message.type === 'ticket.error' ? message.error : undefined);
				}
				break;
			case 'fs.changed':
				invalidate(message.projectId);
				break;
			case 'project.opened':
				if (message.generateIcon) {
					const id = message.projectId;
					void import('#lib/project-icons.ts').then(({ generateOnOpen }) => generateOnOpen(id))
						.catch((error) => console.warn('Project icon generation failed', error));
				}
				focus(message.projectId);
				picking = false;
				settle?.({ projectId: message.projectId });
				break;
			case 'project.error':
				settle?.({ error: message.error });
				break;
		}
	}

	function applyProjects(next: Project[]) {
		const left = focused;
		const selected = activeTab;
		const opened = next.filter((project) => !projects.some((other) => other.id === project.id));
		projects = next;
		if (phone && projects.length && !phoneReady) {
			phoneReady = true;
			preparingHome = true;
			void initializePhone(!listed && launching && !querySource && !(queryProject && queryTab)).finally(() => (preparingHome = false));
		}
		listed = true;
		for (const project of opened) staleGit.add(project.id);
		if (pendingThread) {
			const tab = pendingThread;
			pendingThread = null;
			void tick().then(() => attend(queryProject!, tab));
		}
		if (querySource) {
			void openSource(querySource);
			querySource = null;
		}
		if (left?.worktree && !projects.some((project) => project.id === left.id)) {
			const { parent } = left.worktree;
			if (selected && chats[left.id]?.some(({ id }) => id === selected)) adopting = { projectId: parent, tabId: selected };
			chosen = parent;
		}
		for (const projectId in browsers) {
			if (!projects.some((project) => project.id === projectId)) delete browsers[projectId];
		}
		for (const projectId in openArtifacts) {
			if (!projects.some((project) => project.id === projectId)) delete openArtifacts[projectId];
		}
		for (const projectId in files) {
			if (!projects.some((project) => project.id === projectId)) delete files[projectId];
		}
		for (const projectId of git.keys()) {
			if (!projects.some((project) => project.id === projectId)) git.delete(projectId);
		}
		for (const projectId of staleGit) {
			if (!projects.some((project) => project.id === projectId)) staleGit.delete(projectId);
		}
		for (const projectId in splits) {
			if (!projects.some((project) => project.id === projectId)) delete splits[projectId];
		}
		for (const projectId in chosenTabs) {
			if (!projects.some((project) => project.id === projectId)) delete chosenTabs[projectId];
		}
		for (const projectId in epicTabs) {
			if (!projects.some((project) => project.id === projectId)) delete epicTabs[projectId];
		}
		const kept = Object.entries(epics).filter(([projectId]) => projects.some((project) => project.id === projectId));
		if (kept.length < Object.keys(epics).length) epics = Object.fromEntries(kept);
		const reviewed = Object.entries(prReviews).filter(([projectId]) => projects.some((project) => project.id === projectId));
		if (reviewed.length < Object.keys(prReviews).length) prReviews = Object.fromEntries(reviewed);
		for (const projectId of subscribed) {
			if (!projects.some((project) => project.id === projectId)) subscribed.delete(projectId);
		}
		// Each subscription waits for Git on the same connection that delivers the visible Chat.
		if (shownChats.length) afterPaint(subscribeProjects);
		else subscribeProjects();
		if (!activeTab) warmUp();
	}

	function view() {
		const peek = peeked && visible ? [peeked.id] : [];
		const drawn = drawerShown ? [drawerShown] : [];
		device.send({ type: 'device.view', chatIds: [...new Set([...shownChats, ...drawn, ...peek])], epics: shownEpics });
	}

	function subscribeProjects() {
		for (const { id } of projects) {
			if (subscribed.has(id)) continue;
			subscribed.add(id);
			device.send({ type: 'epics.subscribe', projectId: id });
			device.send({ type: 'pr-reviews.subscribe', projectId: id });
		}
	}

	function mountChat(chat: Chat, active: boolean) {
		// Keep active, recently used, and transient-state Chats mounted; evict older inactive ones to bound DOM and memory.
		return active || recentTabs.includes(chat.id) || !!chatViews[chat.id]?.hasTransientState() || (warm() && chat.running?.some(({ kind }) => kind === 'subagent'));
	}

	/** Tracks tablist horizontal overflow to toggle lightweight edge fades without CSS mask-image or scroll-timeline animations. */
	function trackTabFade(list: HTMLElement) {
		const update = () => {
			const wrap = list.parentElement;
			if (!wrap) return;
			const overflow = list.scrollWidth - list.clientWidth;
			const start = overflow > 1 && list.scrollLeft > 1;
			const end = overflow > 1 && list.scrollLeft < overflow - 1;
			wrap.toggleAttribute('data-fade-start', start);
			wrap.toggleAttribute('data-fade-end', end);
		};
		const observer = new ResizeObserver(update);
		observer.observe(list);
		const mutations = new MutationObserver(update);
		mutations.observe(list, { childList: true });
		list.addEventListener('scroll', update, { passive: true });
		update();
		return () => {
			observer.disconnect();
			mutations.disconnect();
			list.removeEventListener('scroll', update);
		};
	}

	function chatStatus(chat: ChatSummary) {
		if (chat.dormant) return 'done';
		const polling = chat.status === 'working' && waits(chat.activity);
		if (chat.status !== 'done' && !polling) return chat.status;
		return subagentStatuses[chat.id] ?? (polling || chat.background ? 'background' : 'done');
	}

	function next() {
		const row = nextAttention({ items: attentionList, chats: attentionChats, projects: ownProjects, tiles: nested, shown: shownTab });
		if (row) attend(row.projectId, row.tab);
	}

	function attend(projectId: string, tabId: string) {
		if (tabId.startsWith('automation:')) {
			closePanel();
			const [, id, occurrence] = tabId.split(':');
			openAutomations(id, Number(occurrence));
			return;
		}
		if (assistantOf(projectId) !== undefined) return showHome(tabId);
		if (projectId === DRAWER) {
			closePanel();
			void drawer?.show(tabId);
			return;
		}
		if (drawerOpen) drawer?.close();
		focus(projectId);
		const [kind, , slug] = tabId.split(':');
		if (kind === 'epic' && slug) openEpic(projectId, slug);
		else choose(projectId, tabId);
	}

	function showHome(id?: string) {
		if (drawerOpen) drawer?.close();
		if (focused) chosen = focused.id;
		const held = id && assistant?.threads.find((held) => held.id === id || held.chatId === id);
		if (assistant && held) chooseThread(assistant.id, held.id);
		homeSelected = true;
		closePanel();
	}

	function toggleHome() {
		if (atHome && !drawerOpen) {
			homeSelected = false;
			closePanel();
		} else showHome();
	}

	function focus(projectId: string) {
		if (projectId === HOME) return showHome();
		homeSelected = false;
		chosen = projectId;
		closePanel();
	}

	function leavingPanel(action: () => void) {
		return async () => {
			await closePanel();
			action();
		};
	}

	const pullsPanels = swipe({
		share: 0.25,
		allow: (event) => !panel && !(event.target as Element).closest('main.bottom .strip') && !scrolls(event),
		drag: (distance) => (pull = hasSidebar || distance > 0 ? distance : 0),
		release: async (distance, committed) => {
			if (committed && pull) await openPanel(distance > 0 ? 'projects' : 'sidebar');
			pull = 0;
		}
	});

	const blocksTabStripHistory = swipe({
		share: 1,
		holds: (event, distance) => !scrolls(event, distance),
		drag: () => {},
		release: () => {}
	});

	/** Closes a phone Tab dragged up off the strip, or settles it back when it falls short or asks first. */
	function liftsTabs(list: HTMLElement) {
		let tab: HTMLElement | undefined;
		let id: string | undefined;
		return swipe({
			share: 1,
			vertical: true,
			direction: -1,
			allow: (event) => {
				const button = (event.target as Element).closest<HTMLElement>('[data-tab]');
				id = button?.dataset.tab;
				tab = button?.closest<HTMLElement>('[role="tablist"] > *') ?? undefined;
				return !!tab;
			},
			drag: (distance) => {
				tab!.style.translate = `0 ${distance}px`;
				tab!.style.opacity = String(Math.max(0.4, 1 + distance / (2 * list.clientHeight)));
			},
			release: (distance, committed) => {
				if (committed && closeAny(openTabs.get(id!))) return;
				tab!.style.translate = tab!.style.opacity = '';
				settleInto(tab, [{ translate: `0 ${distance}px` }, { translate: '0' }]);
			}
		})(list);
	}

	async function freshen(projectId: string) {
		if (!staleGit.has(projectId)) return;
		staleGit.delete(projectId);
		fetchingGit.get(projectId)?.abort();
		const request = new AbortController();
		fetchingGit.set(projectId, request);
		const loaded = await status(projectId, request.signal).catch(() => undefined);
		if (request.signal.aborted) return;
		fetchingGit.delete(projectId);
		if (loaded && projects.some((project) => project.id === projectId)) git.set(projectId, loaded);
	}

	function pick() {
		picking = true;
	}

	function open(path: string, create?: string): Promise<{ projectId?: string; error?: string }> {
		settle?.({});
		device.send({ type: 'project.open', path, create });
		return new Promise((resolve) => (settle = resolve));
	}

	function reorder(order: string[]) {
		projects = [...order.flatMap((id) => projects.filter((project) => project.id === id)), ...projects.filter((project) => project.worktree)];
		device.send({ type: 'project.reorder', order });
	}

	function stopping(projectId: string) {
		const owned = (id: string) => id === projectId || projects.some((project) => project.id === id && project.worktree?.parent === projectId);
		return stoppedBy(allChats.filter((chat) => owned(ownerKey(chat))), Object.entries(terminals).flatMap(([id, open]) => (owned(id) ? open : [])));
	}

	/** What closing these would stop: busy Chats, then commands still running in Terminals. */
	function stoppedBy(chats: Chat[], shells: Terminal[]): Stopped[] {
		return [
			...chats.filter((chat) => chatStatus(chat) !== 'done').map((chat) => ({ kind: 'chat' as const, label: chat.title ?? chat.rig, agent: chat.agent })),
			...shells.filter(running).flatMap((terminal) => terminal.running ?? []).map((label) => ({ kind: 'command' as const, label }))
		];
	}

	function closeProject(projectId: string, confirmed = false) {
		if (!confirmed && stopping(projectId).length) {
			closingProject = projectId;
			return;
		}
		closingProject = undefined;
		device.send({ type: 'project.close', projectId });
	}

	async function removeWorktree(projectId: string, previous?: DeletionWarning) {
		if (deleting) return;
		deleting = true;
		try {
			const warning = await deleteWorktree(projectId, previous);
			deletion = warning && { projectId, warning, changed: !!previous };
		} catch (cause) {
			deletion = { projectId, error: cause instanceof Error ? cause.message : String(cause) };
		} finally {
			deleting = false;
		}
	}

	function readSessions(projectId: string) {
		if (readingSessions[projectId]) return;
		readingSessions[projectId] = true;
		device.send({ type: 'sessions.list', projectId, limit: RECENT });
	}

	function openHistory() {
		palette = 'history';
	}

	function newTab(projectId: string) {
		return tabItems(rigs(), {
			launch: (rig) => launch(rig, projectId),
			terminal: () => {
				void Promise.resolve(loadTerminalView()).then((module) => module.ensureGhostty());
				device.send({ type: 'terminal.create', projectId });
			},
			browser: () => openBrowser(projectId),
			files: () => openPalette('files'),
			document: () => creator.start(projectId, '', 'document'),
			history: openHistory
		});
	}

	function reopen(projectId: string, session: Pick<FoundSession, 'key' | 'item'>, query?: string) {
		void loadChatView();
		const item = query && 'item' in session ? session.item : undefined;
		if (projectId === DRAWER || (!projectId && atHome)) device.send({ type: 'chat.open', owner: DRAWER, key: session.key, item, query });
		else device.send({ type: 'chat.open', projectId, key: session.key, item, query });
	}

	function searching(projectId: string): Searching {
		return {
			device,
			projectId,
			chats: allChats.filter((chat) => !chat.closing),
			local: new Set(projects.filter((other) => other.worktree?.parent === projectId).map((other) => other.id))
		};
	}

	/** Whether a Session a finder found can be resumed. */
	function selectable({ project, key }: Session) {
		return !project || runsOn(key.agent);
	}

	/** Focuses the Chat driving a Session, or resumes it in its Project, opening that first if it's closed. */
	function resume(session: Session | FoundSession, query?: string) {
		const chat = session.chatId ? allChats.find((chat) => chat.id === session.chatId) : undefined;
		if (chat) return attend(ownerKey(chat), chat.id);
		if (!session.project) return reopen(DRAWER, session, query);
		const projectId = session.project.id;
		if (projects.some((project) => project.id === projectId)) {
			focus(projectId);
			return reopen(projectId, session, query);
		}
		const { path } = session.project;
		open(path).then((opened) => {
			if (opened.error) openError = opened.error;
			else if (opened.projectId) reopen(opened.projectId, session, query);
		});
	}

	function launch(rig: Rig, projectId = drawer?.ownsFocus() ? DRAWER : focused?.id) {
		void loadChatView();
		if (projectId === DRAWER || (!projectId && atHome)) device.send({ type: 'chat.create', owner: DRAWER, rig: rig.name });
		else if (projectId) device.send({ type: 'chat.create', projectId, rig: rig.name });
	}

	function jump(index: number) {
		if (atHome) {
			const held = assistant?.threads[index];
			if (held) showHome(held.id);
			return;
		}
		const tabId = groups.flatMap((group) => group.tabs)[index];
		if (focused && tabId && !closingTabs.has(tabId)) choose(focused.id, tabId);
	}

	function openPalette(scope: Scope) {
		if (focused) listing(focused.id).refresh();
		if (scope === 'all') for (const project of projects) readSessions(project.id);
		tabTarget = drawer?.ownsFocus() ? DRAWER : focused?.id;
		palette = scope;
	}

	function choose(projectId: string, tabId: string) {
		chosenTabs[projectId] = tabId;
		show(projectId, tabId);
	}

	function show(projectId: string, tabId: string) {
		const stored = splits[projectId];
		if (stored) (stored.right.tabs.includes(tabId) ? stored.right : stored.left).active = tabId;
	}

	function showing(tabId: string) {
		return groups.some((group) => group.active === tabId);
	}

	function area(tabId: string) {
		const index = split?.right.tabs.includes(tabId) ? 1 : 0;
		const column = index ? 3 : 1;
		if (!uneven) return `1 / ${column}`;
		return `${strips[0].index === index ? 2 : 1} / ${column} / -1`;
	}

	function place(projectId: string, tabId: string) {
		const split = splits[projectId];
		if (projectId === focused?.id && side === 'right' && !split.left.tabs.includes(tabId) && !split.right.tabs.includes(tabId)) split.right.tabs.push(tabId);
	}

	function move(tabId: string, to: Side) {
		if (!focused) return;
		const source = layout ? layout[to === 'left' ? 'right' : 'left'] : whole;
		if (!source.tabs.includes(tabId)) return;
		const rest = source.tabs.filter((id) => id !== tabId);
		if (rest.length) {
			const kept = { tabs: rest, active: source.active === tabId ? neighbor(source.tabs, tabId, closingTabs) : source.active };
			const moved = { tabs: [...(layout?.[to].tabs ?? []), tabId], active: tabId };
			const [left, right] = to === 'left' ? [moved, kept] : [kept, moved];
			splits[focused.id] = { left, right, ratio: layout?.ratio ?? 0.5 };
		} else delete splits[focused.id];
		choose(focused.id, tabId);
	}

	function grab(event: PointerEvent, id = (event.target as HTMLElement).closest<HTMLElement>('[data-tab]')?.dataset.tab, dismiss?: () => void) {
		if (!id || event.button !== 0 || form() !== 'desktop') return;
		dragging = { id, x: event.clientX, y: event.clientY, moved: false, dismiss };
		dragged = false;
		window.addEventListener('pointermove', drag);
		window.addEventListener('pointerup', drop);
		window.addEventListener('pointercancel', drop);
	}

	function drag(event: PointerEvent) {
		if (!dragging || (!dragging.moved && Math.hypot(event.clientX - dragging.x, event.clientY - dragging.y) < 4)) return;
		if (!dragging.moved) dragging.dismiss?.();
		dragging.moved = true;
		const { left, right, top, bottom, width } = main.getBoundingClientRect();
		const inside = event.clientX >= left && event.clientX < right && event.clientY >= top && event.clientY < bottom;
		dragging.over = inside ? (event.clientX - left < width * (split?.ratio ?? 0.5) ? 'left' : 'right') : undefined;
	}

	function drop(event: PointerEvent) {
		window.removeEventListener('pointermove', drag);
		window.removeEventListener('pointerup', drop);
		window.removeEventListener('pointercancel', drop);
		if (dragging?.moved) {
			dragged = true;
			setTimeout(() => (dragged = false));
			if (event.type === 'pointerup' && dragging.over) move(dragging.id, dragging.over);
		}
		dragging = undefined;
	}

	function resize(event: PointerEvent & { currentTarget: HTMLElement }) {
		if (!focused || !event.currentTarget.hasPointerCapture(event.pointerId)) return;
		const { left, width } = main.getBoundingClientRect();
		splits[focused.id].ratio = Math.min(Math.max((event.clientX - left) / width, 0.25), 0.75);
	}

	function leave(projectId: string, tabId: string) {
		const current = projectId === focused?.id;
		const tabs = current ? openTabs : projectTabs(projectId);
		const ids = current ? tabIds : [...tabs.keys()];
		const closing = current ? closingTabs : closingIds(tabs.values());
		const active = current ? activeTab : chosenTabs[projectId];
		const stored = current ? layout : arrange(splits[projectId], ids, active, closing, new Set(chats[projectId]?.map((chat) => chat.id)));
		const halves = stored ? [stored.left, stored.right] : [{ tabs: ids, active }];
		const group = halves.find((group) => group.tabs.includes(tabId));
		if (!group) return;
		if (group.tabs.length === 1) delete splits[projectId];
		if (tabId !== group.active) return;
		const next = neighbor(group.tabs, tabId, closing) ?? halves.find((other) => other !== group)?.active;
		if (next && tabId === active) choose(projectId, next);
		else if (next) show(projectId, next);
	}

	type ProjectTab = Chat | Terminal | OpenFile | OpenBrowser | OpenArtifact | OpenEpic;

	function describe(projectId: string, tab: ProjectTab): ComponentProps<typeof Tab> {
		if (tab instanceof OpenBrowser) return { variant: 'browser', label: tab.name };
		if (tab instanceof OpenArtifact) return { variant: 'artifact', label: tab.name, tooltip: tab.path };
		if (tab instanceof OpenEpic) return { variant: 'epic', label: tab.name };
		if (tab instanceof OpenFile) {
			const labels = projectId === focused?.id ? fileLabel : work ? documentLabels(files[projectId]) : undefined;
			const against = tab instanceof OpenDiff ? tab.versus : undefined;
			const path = tab instanceof OpenChanges ? 'Uncommitted changes' : tab.deleted ? `${tab.path} (deleted on disk)` : tab.path;
			return {
				variant: tab instanceof OpenDiff || tab instanceof OpenChanges ? 'diff' : 'editor',
				label: labels?.(tab.name) ?? tab.name, against, tooltip: against ? `${path}\n${against}` : path,
				dirty: tab.dirty, deleted: tab.deleted
			};
		}
		if ('state' in tab) return {
			variant: 'terminal', label: tab.label,
			ended: tab.state === 'ended', closing: tab.state === 'closing'
		};
		const agent = { variant: 'agent', label: tab.title ?? tab.rig, agent: tab.agent } as const;
		if (tab.closing) return { ...agent, closing: true };
		return {
			...agent, dormant: tab.dormant, fresh: !tab.title, status: tab.dormant ? undefined : chatStatus(tab),
			...marks.get(tab.id), tooltip: tab.title && `${tab.title}\n${tab.rig}`
		};
	}

	function tabEntry(projectId: string, tab: ProjectTab, dismiss?: () => void) {
		const display = describe(projectId, tab);
		const close = () => { dismiss?.(); closeAny(tab); };
		const rename = tab instanceof OpenFile && !(tab instanceof OpenDiff || tab instanceof OpenConfig || tab instanceof OpenChanges)
			? () => {
				dismiss?.();
				renameOwner = projectId;
				renamer?.start(tab.path, false);
			} : undefined;
		return {
			identity: tabKey(projectId, tab.id), display, close,
			menu: [{ label: display.ended ? 'Dismiss' : 'Close', onselect: close }, ...(rename ? [{ label: 'Rename', onselect: rename }] : [])],
			select: () => {
				if (dragged) return;
				dismiss?.();
				if (drawerOpen) drawer?.close();
				if (projectId !== focused?.id) focus(projectId);
				choose(projectId, tab.id);
				closePanel();
			},
			keydown: (event: KeyboardEvent) => {
				if (event.key !== 'F2' || !rename || event.ctrlKey || event.metaKey) return;
				event.preventDefault();
				rename();
			}
		};
	}

	function closeTab(projectId: string, terminalId: string, confirmed = false) {
		const terminal = terminals[projectId]?.find((terminal) => terminal.id === terminalId);
		if (!confirmed && terminal && running(terminal)) {
			closingTerminal = terminal;
			return;
		}
		closingTerminal = undefined;
		leave(projectId, terminalId);
		device.send({ type: 'terminal.close', terminalId });
	}

	function openTabPicker(target = drawer?.ownsFocus() ? DRAWER : focused?.id) {
		if (!target && atHome) return homeView?.newThread();
		tabTarget = target;
		if (!tabTarget) return;
		palette = 'tabs';
	}

	function openTerminal(target = drawer?.ownsFocus() ? DRAWER : focused?.id) {
		if (target === DRAWER || (!target && atHome)) {
			drawer?.newTerminal();
		} else if (target && supports(hostInfo(), 'terminals')) {
			void loadTerminalView();
			device.send({ type: 'terminal.create', projectId: target });
		}
	}

	function finishTabSelection(event: Event) {
		if (!afterPalette) return;
		event.preventDefault();
		const open = afterPalette;
		afterPalette = undefined;
		open();
	}

	function closeActiveTab(target: Element | null) {
		if (drawer?.ownsFocus()) return drawer.closeActiveTab();
		if (atHome) return homeView?.closeActiveTab();
		const id = target instanceof HTMLIFrameElement ? target.closest<HTMLElement>('[data-tab-view]')?.dataset.tabView : activeTab;
		if (id && showing(id)) closeAny(openTabs.get(id));
	}

	/** Closes a Tab, returning false when it asks to confirm first. */
	function closeAny(tab: ProjectTab | undefined) {
		if (!tab) return false;
		if (tab instanceof OpenFile) closeFile(tab);
		else if (tab instanceof OpenBrowser) closeBrowser(tab);
		else if (tab instanceof OpenArtifact) closeArtifact(tab);
		else if (tab instanceof OpenEpic) closeEpic(tab);
		else if ('state' in tab) closeTab(ownerKey(tab), tab.id);
		else closeChat(tab);
		return !(closing || closingChat || closingTerminal);
	}

	function openChat(chat: Chat) {
		attend(ownerKey(chat), chat.id);
	}

	async function openSource(id: string) {
		try {
			const found = await sourceOf(id);
			if ('session' in found) {
				if (drawerOpen && found.session.project) drawer?.close();
				return resume(found.session);
			}
			const chat = allChats.find((chat) => chat.id === found.chatId);
			if (chat) openChat(chat);
		} catch (error) {
			openError = (error as Error).message;
		}
	}

	function closeChat(chat: Chat, confirmed = false) {
		const owner = ownerKey(chat);
		if (!confirmed && (chatStatus(chat) !== 'done' || heldBy(epics[owner] ?? [], chat.id))) {
			closingChat = chat;
			return;
		}
		closingChat = undefined;
		if (!outsideProject(owner)) leave(owner, chat.id);
		device.send({ type: 'chat.close', chatId: chat.id });
	}

	function openTab<T extends OpenFile>(tab: T): T {
		files[tab.projectId] ??= [];
		const open = files[tab.projectId];
		const existing = open.find((file) => file.id === tab.id) as T | undefined;
		if (!existing) {
			open.push(tab);
			place(tab.projectId, tab.id);
		}
		choose(tab.projectId, tab.id);
		closePanel();
		return existing ?? tab;
	}

	function openFile(projectId: string, path: string, cursor?: Cursor, write = false) {
		if (write) markdownModes[edition()] = 'write';
		const artifact = git.get(projectId)?.isRepo === false ? artifactOf(path) : undefined;
		if (artifact) return openArtifact(projectId, artifact);
		const created = new OpenFile(projectId, path);
		const file = openTab(created);
		if (file === created && !mediaKind(path) && !(image(path) && !/\.svg$/i.test(path)) && !documentKind(path)) {
			void loadEditor();
			file.prefetch();
		}
		if (cursor) file.cursor = cursor;
	}

	function openBrowser(projectId: string, url = '') {
		if (!supports(hostInfo(), 'dev-browser')) return;
		browsers[projectId] ??= [];
		const open = browsers[projectId];
		let browser = url ? open.find((browser) => browser.url === url) : undefined;
		if (!browser) {
			browser = new OpenBrowser(projectId);
			browser.url = url;
			open.push(browser);
			place(projectId, browser.id);
		}
		choose(projectId, browser.id);
		closePanel();
	}

	function closeBrowser(browser: OpenBrowser) {
		leave(browser.projectId, browser.id);
		browsers[browser.projectId] = browsers[browser.projectId].filter((open) => open.id !== browser.id);
	}

	function edited(item: Item): string[] {
		return item.kind === 'subagent' ? item.items.flatMap(edited) : item.kind === 'edit' ? [item.path] : [];
	}

	/** Credits the Artifacts a Chat in a local Project writes to it, and opens one beside the Chat when the Chat first writes its index page. */
	function follow(chatId: string, index: number, before: Item | undefined, item: Item) {
		const paths = edited(item);
		const chat = paths.length ? allChats.find((chat) => chat.id === chatId) : undefined;
		const projectId = chat && projectOf(chat);
		if (!projectId) return;
		const root = projects.find((project) => project.id === projectId)?.path;
		if (!root) return;
		const relative = (path: string) => projectRelative(root, path, hostInfo());
		const wrote = (page: string) => (item: Item) => edited(item).some((path) => relative(path) === page);
		for (const path of new Set(paths.map(relative))) {
			const artifact = path && artifactOf(path);
			if (!artifact) continue;
			const id = new OpenArtifact(projectId, artifact).id;
			changers.set(id, chatId);
			if (path !== `${artifact}/index.html` || offered.has(id) || !turning.has(chatId) || !showing(chatId)) continue;
			const earlier = itemsOf(chatId).slice(0, index);
			if ((before && wrote(path)(before)) || loadedFrom(earlier) || earlier.some(wrote(path))) continue;
			offered.add(id);
			openBeside(projectId, artifact, chatId);
		}
	}

	function openBeside(projectId: string, path: string, beside: string) {
		openArtifacts[projectId] ??= [];
		const artifact = new OpenArtifact(projectId, path);
		if (openArtifacts[projectId].some((open) => open.id === artifact.id)) return;
		openArtifacts[projectId].push(artifact);
		place(projectId, artifact.id);
		if (projectId !== focused?.id || form() !== 'desktop') return;
		move(artifact.id, splits[projectId]?.right.tabs.includes(beside) ? 'left' : 'right');
		choose(projectId, artifact.id);
	}

	/** Shows a script error in an Artifact to the Agent of the Chat that last changed it, with the user's next message. */
	async function relay(artifact: OpenArtifact, message: string) {
		if (artifactOf(artifact.path) !== artifact.path) return;
		const chatId = changers.get(artifact.id) ?? (await listArtifacts(artifact.projectId).catch(() => [])).find((listed) => listed.path === artifact.path)?.chat?.id;
		if (chatId) device.send({ type: 'chat.render.error', chatId, artifact: artifact.path, message });
	}

	function openArtifact(projectId: string, path: string) {
		openArtifacts[projectId] ??= [];
		const artifact = new OpenArtifact(projectId, path);
		if (!openArtifacts[projectId].some((open) => open.id === artifact.id)) {
			openArtifacts[projectId].push(artifact);
			place(projectId, artifact.id);
		}
		choose(projectId, artifact.id);
		closePanel();
	}

	function closeArtifact(artifact: OpenArtifact) {
		leave(artifact.projectId, artifact.id);
		openArtifacts[artifact.projectId] = openArtifacts[artifact.projectId].filter((open) => open.id !== artifact.id);
	}

	function openEpic(projectId: string, slug: string) {
		epicTabs[projectId] ??= [];
		const open = epicTabs[projectId];
		let epic = open.find((epic) => epic.slug === slug);
		if (!epic) {
			epic = new OpenEpic(projectId, slug);
			open.push(epic);
			place(projectId, epic.id);
		}
		choose(projectId, epic.id);
		closePanel();
	}

	function closeEpic(epic: OpenEpic) {
		leave(epic.projectId, epic.id);
		epicTabs[epic.projectId] = epicTabs[epic.projectId].filter((open) => open !== epic);
	}

	function closeArchived(projectId: string, incoming: Epic[]) {
		const archived = incoming.filter((epic) => epic.archived && epics[projectId]?.some((previous) => previous.slug === epic.slug && !previous.archived)).map((epic) => epic.slug);
		for (const epic of (epicTabs[projectId] ?? []).filter((open) => archived.includes(open.slug))) closeEpic(epic);
	}

	function openConfig() {
		palette = undefined;
		if (focused) openTab(new OpenConfig(focused.id));
		else unfocused = true;
	}

	function openDiff(projectId: string, { path, from }: Change, against: Against, draft?: string, replace = false) {
		const diff = openTab(new OpenDiff(projectId, path, against, from));
		if (!comparing(against)) return;
		diff.path = path;
		diff.from = from;
		diff.draft = replace ? undefined : draft;
		diff.replacing = replace ? draft : undefined;
	}

	/** Shows a Comparison, or without one returns to the last plain Comparison this Device chose. */
	function compare(projectId: string, selection?: Selection | Reviewing) {
		if (selection && 'target' in selection) plainComparisons[projectId] = selection;
		const next = selection ?? plainComparisons[projectId];
		if (next) comparisons[projectId] = next;
		else delete comparisons[projectId];
	}

	function showComparison(projectId: string, selection: Selection) {
		compare(projectId, selection);
		section = 'compare';
		sidebar = true;
		if (phone) openPanel('sidebar');
	}

	async function openSearch() {
		if (!focused) return;
		section = 'files';
		sidebar = true;
		if (phone) await openPanel('sidebar');
		await tick();
		sidebarView?.focusSearch();
	}

	function showDiff(file: OpenFile, disk: string, buffer: string) {
		openTab(new OpenDiff(file.projectId, file.path, 'disk')).snapshot = { disk, buffer };
	}

	function retarget(projectId: string, from: string, to: string) {
		const open = files[projectId] ?? [];
		const ids = new Map<string, string>();
		for (const file of open) {
			if (file instanceof OpenDiff || file instanceof OpenConfig || file instanceof OpenChanges || (file.path !== from && !file.path.startsWith(`${from}/`))) continue;
			const moved = new OpenFile(projectId, to + file.path.slice(from.length));
			if (open.some((other) => other.id === moved.id)) continue;
			ids.set(file.id, moved.id);
			file.path = moved.path;
		}
		openArtifacts[projectId] = (openArtifacts[projectId] ?? []).map((artifact) => {
			if (artifact.path !== from && !artifact.path.startsWith(`${from}/`)) return artifact;
			const moved = new OpenArtifact(projectId, to + artifact.path.slice(from.length));
			ids.set(artifact.id, moved.id);
			return moved;
		});
		const swap = (id: string) => ids.get(id) ?? id;
		if (chosenTabs[projectId]) chosenTabs[projectId] = swap(chosenTabs[projectId]);
		const stored = splits[projectId];
		for (const group of stored ? [stored.left, stored.right] : []) {
			group.tabs = group.tabs.map(swap);
			if (group.active) group.active = swap(group.active);
		}
	}

	function closeFile(file: OpenFile, discard = false) {
		if (file.dirty && !discard) {
			closing = file;
			return;
		}
		closing = undefined;
		leave(file.projectId, file.id);
		files[file.projectId] = files[file.projectId].filter((open) => open !== file);
	}
</script>

<svelte:document onvisibilitychange={() => (visible = document.visibilityState === 'visible')} />

<svelte:window onpagehide={() => sendClosing(deviceLayout)} />

{#snippet automationsButton()}
	<IconButton label="Automations" title="Automations" aria-haspopup="dialog" aria-expanded={automationsView.open} onclick={() => openAutomations()}><Alarm /></IconButton>
{/snippet}

{#snippet reloadNotice()}
	<FloatingBar edge="top" docked={settingsState.open} tone="waiting" role="status">
		<span>{dirty ? 'Save your edits to reload the update.' : 'Stampede updated.'}</span>
		<Button disabled={dirty} onclick={async () => { await putLayout(deviceLayout); location.reload(); }}>Reload</Button>
	</FloatingBar>
{/snippet}

{#snippet settings()}
	<Settings {update} running={runningVersion} {device} projectId={focused?.id} reloadNotice={showReload ? reloadNotice : undefined} onstageterminal={(id) => { closePanel(); void drawer?.show(id); }} />
{/snippet}

{#snippet attention()}
	<SchemeToggle />
	{@render automationsButton()}
	{@render settings()}
	{@render drawerButton()}
{/snippet}

{#snippet drawerButton()}
	<IconButton label="Drawer" title="Drawer (Ctrl+`)" onclick={leavingPanel(() => drawer?.toggle())}><Tray /></IconButton>
{/snippet}

{#snippet list(projectRow: Snippet<[Project | undefined, Snippet<[string]>, Map<string, number>]>, order: Project[])}
	<AttentionList
		rail={railTabs}
		items={attentionList}
		chats={attentionChats}
		projects={order}
		{projectRow}
		labels={projectLabels}
		tiles={nested}
		{epics}
		status={chatStatus}
		transcript={itemsOf}
		{device}
		shown={shownTab}
		visible={visible && (!phone || panel === 'projects')}
		sheet={phone ? { peek: phonePeek(), open: openPhonePeek, close: closePhonePeek } : undefined}
		onattend={attend}
		onfile={(projectId, path, cursor) => {
			const project = projects.find(({ id }) => id === projectId);
			const relative = project && projectRelative(project.path, path, hostInfo());
			if (!relative) return false;
			focus(projectId);
			openFile(projectId, relative, cursor);
			return true;
		}}
		onpeek={(chat) => (peeked = chat)}
	/>
{/snippet}

{#snippet launchpad(project: Project)}
	{#key project.id}
		<Launchpad
			projectId={project.id}
			name={projectLabels.get(project.id) ?? project.path}
			path={project.path}
			git={git.get(project.id)}
			items={newTab(project.id)}
			sessions={sessions[project.id] ?? []}
			reading={!!readingSessions[project.id]}
			search={searching(project.id)}
			{searchable}
			{selectable}
			waiting={allChats.filter((chat) => waitingChats.has(chat.id) && projects.find((other) => other.id === ownerKey(chat))?.worktree?.parent === project.id)}
			{marks}
			labels={projectLabels}
			onread={() => readSessions(project.id)}
			onrigs={() => (phone ? (starting = true) : openTabPicker())}
			onsession={resume}
			onchat={(chat) => attend(ownerKey(chat), chat.id)}
			onsetup={(agent, step) => device.send({ type: `setup.${step}`, agent, projectId: project.id })}
		/>
	{/key}
{/snippet}

{#snippet meters()}
	<Usage readings={usage} {codexResets} />
{/snippet}

{#snippet sidebarPanel()}
	<Sidebar
		bind:this={sidebarView}
		activePath={fileTabs.find((file) => file.id === activeTab)?.path}
		open={phone || (sidebar && hasSidebar)}
		visible={visible && (phone ? panel === 'sidebar' || pull < 0 : sidebar && hasSidebar)}
		project={focused}
		{label}
		git={focused && git.get(focused.id)}
		trunk={focused && trunks[focused.id]}
		{device}
		bind:section
		meters={rail ? undefined : meters}
		epics={focused && epics[focused.id]}
		comparison={focused && comparisons[focused.id]}
		chats={focused && chats[focused.id]}
		reviews={focused && prReviews[focused.id]}
		{activeDiff}
		oncompare={(selection) => focused && compare(focused.id, selection)}
		onchat={(chatId) => focused && attend(focused.id, chatId)}
		onresume={(key) => focused && reopen(focused.id, { key })}
		onopen={(path, cursor, write) => focused && openFile(focused.id, path, cursor, write)}
		onrename={(from, to) => focused && retarget(focused.id, from, to)}
		onartifact={(path) => focused && openArtifact(focused.id, path)}
		onremoveartifact={(path) => focused && openArtifacts[focused.id]?.filter((artifact) => artifact.path === path).forEach(closeArtifact)}
		ondiff={(change, against, draft, replace) => focused && openDiff(focused.id, change, against, draft, replace)}
		onchanges={(projectId) => openTab(new OpenChanges(projectId))}
		onepic={(slug) => focused && openEpic(focused.id, slug)}
		onfocus={focus}
	>
		{#snippet toggle()}{@render sidebarToggle(true)}{/snippet}
		{#snippet homePanel()}
			{#if atHome && assistant && homeView}
				<HomeSidebar {assistant} view={homeView} />
			{/if}
		{/snippet}
	</Sidebar>
{/snippet}

{#snippet sidebarToggle(inside: boolean)}
	<IconButton
		label="Sidebar"
		title="Sidebar"
		aria-expanded={sidebar}
		onclick={() => ((handoff = true), (sidebar = !sidebar))}
		{@attach (node) => {
			if (sidebar === inside && handoff) {
				handoff = false;
				node.focus();
			}
		}}
	>
		<SidebarSimple style={sidebarPosition.side === 'right' ? 'transform: scaleX(-1)' : undefined} />
	</IconButton>
{/snippet}

{#snippet newTabButton(projectId: string, text: boolean)}
	<Menu items={menuItems(newTab(projectId))}>
		{#snippet trigger(props)}
			{#if railActions && !rail}
				<IconButton {...props} label="New Tab" title="New Tab (Ctrl/Cmd+T)"><PlusCircle /></IconButton>
			{:else if text}
				<Button {...props} variant="ghost" size="sm" title="New tab (Ctrl/Cmd+T)"><Plus />New Tab</Button>
			{:else}
				<Button {...props} variant="ghost" size="sm" aria-label="New Tab" title="New tab (Ctrl/Cmd+T)"><Plus /></Button>
			{/if}
		{/snippet}
	</Menu>
{/snippet}

{#snippet homeActions()}
	<IconButton label="New Thread" title="New Thread (Ctrl/Cmd+T)" onclick={() => homeView?.newThread()}><Plus /></IconButton>
	{#if !phone && !sidebar}{@render sidebarToggle(false)}{/if}
{/snippet}

{#snippet projectActions()}
	{#if focused}
		{@const projectId = focused.id}
		{#if phone}
			<Button variant="ghost" size="sm" onclick={leavingPanel(() => (starting = true))}><Plus />New Tab</Button>
		{:else}
			{@render newTabButton(projectId, true)}
		{/if}
		<HistoryButton compact={!rail} onclick={leavingPanel(openHistory)} />
		{#if work}
			<IconButton label="New document" title="New document" onclick={leavingPanel(() => creator.start(projectId, '', 'document'))}><FilePlus /></IconButton>
		{/if}
		{#if !phone && !sidebar}{@render sidebarToggle(false)}{/if}
	{/if}
{/snippet}

{#snippet tabList(owner: string, dismiss: () => void)}
	{#if owner === HOME && assistant && homeView}
		{#each assistant.threads as held (held.id)}
			{@const action = homeView.entry(assistant, held, dismiss)}
			<RailTab {action} identity={action.identity} active={held.id === thread?.id} />
		{/each}
	{:else}
		{@render projectTabList(owner, dismiss)}
	{/if}
{/snippet}

{#snippet projectTabList(owner: string, dismiss: () => void)}
	{@const current = owner === focused?.id}
	{@const tabs = current ? openTabs : projectTabs(owner)}
	{@const sides = current ? groups : [{ tabs: [...tabs.keys()], active: chosenTabs[owner] }]}
	{#each sides as group, index}
		{#if sides.length > 1}
			<ListLabel>{index ? 'Right' : 'Left'}{#if group.active === activeTab}<span>Focused</span>{/if}</ListLabel>
		{/if}
		{#each group.tabs as id (id)}
			{@const action = tabEntry(owner, tabs.get(id)!, dismiss)}
			<RailTab {action} identity={action.identity} active={group.active === id} grab={current ? (event) => grab(event, id, dismiss) : undefined} />
		{:else}
			<ListLabel>No open Tabs</ListLabel>
		{/each}
	{/each}
{/snippet}

{#snippet workspace()}
	<main
		bind:this={main}
		class:bottom={phone}
		style:grid-template-columns={split &&
			`minmax(0, ${split.ratio}fr) var(--border-width) minmax(0, ${1 - split.ratio}fr)`}
	>
		<TooltipGroup>
			{#each !atHome && (focused || phone) ? strips : [] as { index, active, tabs } (index)}
				<div
					class="strip"
					class:current={!phone && active === activeTab}
					role="presentation"
					style:grid-column={index * 2 + 1}
					onfocusin={(event) => {
						if (!(event.target as Element).closest('[role="tablist"]') && focused && active) choose(focused.id, active);
					}}
					onpointerdown={grab}
					{@attach phone && blocksTabStripHistory}
				>
					{#if !railActions && !phone && !sidebar && focused && sidebarPosition.side === 'left' && index === 0}
						{@render sidebarToggle(false)}
					{/if}
					<div class="tablist-wrap">
						<div
							role="tablist"
							aria-label={split ? `${index ? 'Right' : 'Left'} Tabs` : 'Tabs'}
							onwheel={(event) => {
								if (Math.abs(event.deltaY) > Math.abs(event.deltaX)) event.currentTarget.scrollLeft += event.deltaY;
							}}
							{@attach trackTabFade}
							{@attach phone && liftsTabs}
						>
						{#if focused}
							{@const projectId = focused.id}
							{@const others = tabs.findIndex((id) => !chatIds.has(id))}
							{#each tabs as id, position (id)}
								{#if position && position === others}<span class="separator" aria-hidden="true"></span>{/if}
								{@const entry = tabEntry(projectId, openTabs.get(id)!)}
								{#if entry.display.closing}
									<Tab {...entry.display} identity={entry.identity} bottom={phone} />
								{:else}
									<Menu context items={entry.menu}>
										{#snippet trigger(props)}
											<Tab
												{...props}
												{...entry.display}
												identity={entry.identity}
												data-tab={id}
												bottom={phone}
												active={id === active}
												onclose={entry.close}
												onclick={entry.select}
												onkeydown={entry.keydown}
											/>
										{/snippet}
									</Menu>
								{/if}
							{/each}
						{/if}
						</div>
					</div>
					{#if !railActions}
						{#if focused && phone}
							<IconButton label="New Tab" onclick={() => (starting = true)}><Plus /></IconButton>
						{:else if focused}
							{@render newTabButton(focused.id, !tabs.length)}
						{/if}
						<span class="fill"></span>
						{#if !phone && active && chatIds.has(active) && !openSubagents[active]?.length}
							<MessageNav items={itemsOf(active)} scroller={transcripts[active]} reveal={(item, land) => chatViews[active]?.reveal(item, land)} />
						{/if}
						{#if focused && index === groups.length - 1}
							{@const projectId = focused.id}
							{#if work && tabs.length && !phone && !split}
								<span class="new-document">
									<Button variant="ghost" onclick={() => creator.start(projectId, '', 'document')}><Plus />New document</Button>
								</span>
							{/if}
							<HistoryButton onclick={openHistory} />
						{/if}
						{#if !phone && !sidebar && focused && sidebarPosition.side === 'right' && index === groups.length - 1}
							{@render sidebarToggle(false)}
						{/if}
					{/if}
				</div>
			{/each}
		</TooltipGroup>
		{#if split}
			<div
				class="divider"
				role="separator"
				aria-orientation="vertical"
				aria-valuemin={25}
				aria-valuemax={75}
				aria-valuenow={Math.round(split.ratio * 100)}
				onpointerdown={(event) => {
					event.preventDefault();
					event.currentTarget.setPointerCapture(event.pointerId);
				}}
				onpointermove={resize}
			></div>
		{/if}
		<div class="tabs" class:uneven>
			{#each Object.values(browsers).flat() as browser (browser.id)}
				{#if supports(hostInfo(), 'dev-browser')}
					<div class="view" data-tab-view={browser.id} hidden={!showing(browser.id)} style:grid-area={area(browser.id)} onfocusin={() => choose(browser.projectId, browser.id)}>
						<LazyTab active={showing(browser.id)}>
							{#await loadBrowser() then { default: Browser }}
								<Browser {browser} focused={browser.id === activeTab} />
							{/await}
						</LazyTab>
					</div>
				{/if}
			{/each}
			{#each Object.values(openArtifacts).flat() as artifact (artifact.id)}
				<div class="view" data-tab-view={artifact.id} hidden={!showing(artifact.id)} style:grid-area={area(artifact.id)} onfocusin={() => choose(artifact.projectId, artifact.id)}>
					<LazyTab active={showing(artifact.id)}>
						{#await loadArtifactView() then { default: ArtifactView }}
							<ArtifactView {artifact} {device} onerror={(message) => relay(artifact, message)} />
						{/await}
					</LazyTab>
				</div>
			{/each}
			{#each Object.values(epicTabs).flat() as epic (epic.id)}
				<div class="view" hidden={!showing(epic.id)} style:grid-area={area(epic.id)} onfocusin={() => choose(epic.projectId, epic.id)}>
					<LazyTab active={showing(epic.id)}>
						{#await loadEpicView() then { default: EpicView }}
							<EpicView
								open={epic}
								epic={epics[epic.projectId]?.find((listed) => listed.slug === epic.slug)}
								loaded={!!epics[epic.projectId]}
								active={showing(epic.id)}
								{device}
								chats={allChats}
								oncompare={(selection) => showComparison(epic.projectId, selection)}
								onchat={(chatId) => {
									const chat = allChats.find(({ id }) => id === chatId);
									if (chat) attend(ownerKey(chat), chatId);
								}}
							/>
						{/await}
					</LazyTab>
				</div>
			{/each}
			{#each Object.keys(terminals) as projectId (projectId)}
				{@const project = projects.find((project) => project.id === projectId)}
				{#each terminals[projectId] as terminal (terminal.id)}
					{@const ended = terminal.state === 'ended'}
					<div
						class="view"
						hidden={!showing(terminal.id)}
						style:grid-area={area(terminal.id)}
						onfocusin={() => choose(projectId, terminal.id)}
					>
						{#if showing(terminal.id) || recentTabs.includes(terminal.id) || !!terminal.pending}
							{#await loadTerminalView() then { default: TerminalView }}
								<TerminalView
									{device}
									terminalId={terminal.id}
									pending={terminal.pending}
									active={showing(terminal.id)}
									displayed={foreground}
									focused={terminal.id === activeTab && !drawerOpen}
									{ended}
									{project}
									onopen={(path, cursor) => openFile(projectId, path, cursor)}
									onbrowse={supports(hostInfo(), 'dev-browser') ? (url) => openBrowser(projectId, url) : undefined}
								>
									{#if ended}
										<div class="ended" role="status">
											<span class="message"><Power /> Lost to a Host reboot; showing its last output.</span>
											<div class="choices">
												<Button onclick={() => closeTab(projectId, terminal.id)}>Dismiss</Button>
											</div>
										</div>
									{/if}
								</TerminalView>
							{/await}
						{/if}
					</div>
				{/each}
			{/each}
			{#each allChats.filter((chat) => projectOf(chat)).sort(openedFirst) as chat (chat.id)}
				{@const projectId = ownerKey(chat)}
				<div
					class="view"
					hidden={!showing(chat.id)}
					data-tab-view={chat.id}
					style:grid-area={area(chat.id)}
					onfocusin={() => choose(projectId, chat.id)}
				>
					{#if mountChat(chat, showing(chat.id))}
						{#await loadChatView() then { default: ChatView }}
							<ChatView
								bind:this={chatViews[chat.id]}
								floatingNav={railActions}
								{device}
								{chat}
								chats={allChats}
								movable={!chat.dormant && !chat.locationError}
								onchat={openChat}
								onsource={openSource}
								onthread={showHome}
								items={itemsOf(chat.id)}
								opened={openSubagents[chat.id] ?? []}
								bind:scroller={transcripts[chat.id]}
								onopen={(path) => (openSubagents[chat.id] = path)}
								active={showing(chat.id)}
								focused={chat.id === activeTab}
								project={projectLabels.get(projectId)}
								root={chat.locationError ? undefined : projects.find(({ id }) => id === projectId)?.path}
								branch={chat.locationError ? undefined : git.get(projectId)?.branch}
								changes={chat.locationError ? 0 : git.get(projectId)?.changes.length ?? 0}
								onchanges={() => openTab(new OpenChanges(projectId))}
								{codexResets}
								ondiff={chat.locationError ? undefined : (path) => openTab(new OpenDiff(projectId, path, 'HEAD'))}
								onfile={chat.locationError ? undefined : (path, cursor) => openFile(projectId, path, cursor)}
								onartifact={chat.locationError ? undefined : (path) => openArtifact(projectId, path)}
							/>
						{/await}
					{/if}
				</div>
			{/each}
			{#each Object.entries(files) as [projectId, open] (projectId)}
				{#each open as file (file)}
					{@const onshowdiff = (disk: string, buffer: string) => showDiff(file, disk, buffer)}
					{@const active = showing(file.id)}
					<div
						class="view"
						hidden={!active}
						data-tab-view={file.id}
						style:grid-area={area(file.id)}
						onfocusin={() => choose(file.projectId, file.id)}
					>
						<LazyTab {active} pending={() => warm() ? file.watchPresence(device) : undefined}>
							<FileView
								{file}
								{device}
								git={git.get(file.projectId)}
								reviews={prReviews[file.projectId]}
								{servers}
								{active}
								displayed={active && foreground}
								focused={file.id === activeTab}
								keepView={recentTabs.includes(file.id)}
								bind:markdownMode={markdownModes[edition()]}
								bind:documentTheme
								{onshowdiff}
								onopen={(path) => openFile(file.projectId, path)}
							/>
						</LazyTab>
					</div>
				{/each}
			{/each}
			{#if dragging?.moved}
				{@const ratio = split?.ratio ?? 0.5}
				<div class="zones">
					<div class="zone" class:over={dragging.over === 'left'} style:flex-grow={ratio}></div>
					<div class="zone" class:over={dragging.over === 'right'} style:flex-grow={1 - ratio}></div>
				</div>
			{/if}
			<Home bind:this={homeView} showing={atHome} {drawerOpen} {threadChats} {device} chatView={sharedChat}
				onshow={showHome} status={chatStatus} {marks} onclosechat={closeChat}
				onrigs={() => openSettings('rigs')} onsetup={(agent, step) => device.send({ type: `setup.${step}`, agent })}>
				{#snippet toggle()}{#if !phone && !sidebar}{@render sidebarToggle(false)}{/if}{/snippet}
			</Home>
			{#if focused && tabIds.every((id) => closingTabs.has(id))}
				{@render launchpad(focused)}
			{:else if !atHome && !focused && listed && !picking}
				<div class="empty">
					<div class="brand">
						<WelcomeMark />
						<span>Stampede{#if work}{' '}<span class="edition">Work</span>{/if}</span>
					</div>
					{#if work && (!connected || settingUp()) && !skippedSetup}
						<h2>Connect your AI</h2>
						<p class="lede">Which account would you like to use with Stampede Work?</p>
						<WorkAgents onterminal={(agent, step) => device.send({ type: `setup.${step}`, agent })} />
						<Button variant="link" onclick={() => (skippedSetup = true)}>{connected ? 'Continue' : 'Skip for now'}</Button>
					{:else}
						{#if work}
							<h2>Open a folder to start</h2>
							<p class="lede">Choose or create a folder. Its Chats and files stay together as a Project.</p>
						{:else}
							<h2>Open a Project</h2>
							<p class="lede">Choose or create a folder. Its Chats, Terminals and Git stay together as a Project.</p>
						{/if}
						{#await loadPicker() then { default: Picker }}
							<Picker {device} onopen={open} onlocate={() => openSettings('projects')} autofocus={!phone} />
						{/await}
						{#if work && connected}<Button variant="link" onclick={() => drawer?.toggle()}>Start a quick Chat</Button>{/if}
					{/if}
				</div>
			{/if}
		</div>
	</main>
{/snippet}

{#if phone}
	<div class="phone">
		<header>
			<Counted count={attentionList.length} title="{attentionList.length} {attentionList.length === 1 ? 'needs' : 'need'} attention">
				<IconButton label="Projects" aria-expanded={panel === 'projects'} onclick={() => openPanel('projects')}>
					{#if focused}<span class="mark-tile squircle"><ProjectIcon project={focused} /></span>{:else if atHome}<img class="home-icon" src="/icons/home.svg" alt="" />{:else}<Folders />{/if}
				</IconButton>
			</Counted>
			<h1>
				<span class="name">{label ?? hostName() ?? 'Stampede'}</span>
				{#if focusedGit?.branch}<span class="branch">{focusedGit.branch}</span>{/if}
			</h1>
			{#if hasSidebar}
				{#if focused}{#key focused.id}<SnapshotStatus projectId={focused.id} {device} />{/key}{/if}
				<IconButton label="Sidebar" aria-expanded={panel === 'sidebar'} onclick={() => openPanel('sidebar')}>
					<SidebarSimple style="transform: scaleX(-1)" />
				</IconButton>
			{/if}
		</header>
		<div class="page" {@attach pullsPanels}>
			{@render workspace()}
		</div>
		{#if themeBar.choice}{#await loadThemeBar() then { default: ThemeBar }}<ThemeBar choice={themeBar.choice} />{/await}{/if}
	</div>
	<Sheet label="Projects" side="left" open={panel === 'projects'} pull={Math.max(pull, 0)} onclose={closePanel}>
		{#if panel === 'projects' || pull > 0 || warm()}
			<div class="sheet-header">
				<h2>Projects{#if hostName()}{' '}<span class="host">{hostName()}</span>{/if}</h2>
				{@render settings()}
				{@render automationsButton()}
				{@render drawerButton()}
			</div>
			<Usage readings={usage} {codexResets} />
			<Rail
				phone
				{actions}
				bind:folded
				projects={ownProjects}
				labels={projectLabels}
				worktrees={nested}
				{epics}
				{roots}
				{working}
				{background}
				focused={atHome ? HOME : focused?.id}
				onfocus={focus}
				onreorder={reorder}
				onclose={(projectId) => closeProject(projectId)}
				ondelete={(projectId) => removeWorktree(projectId)}
				onworktree={(project) => (branching = project)}
				onmenu={freshen}
				onpick={pick}
				onicon={(project) => (iconProject = project)}
				{needs}
				{trunks}
				{list}
			/>
		{/if}
	</Sheet>
	{#if hasSidebar}
		<Sheet label="Sidebar" side="right" open={panel === 'sidebar'} pull={Math.max(-pull, 0)} onclose={closePanel}>
			{#if panel === 'sidebar' || pull < 0 || warm()}
				<div class="sheet-header">
					<h2>{label}</h2>
					<IconButton label="Close Sidebar" onclick={closePanel}><X /></IconButton>
				</div>
				{@render sidebarPanel()}
			{/if}
		</Sheet>
	{/if}
{:else}
	<div class="desktop" class:compact-lists={finePointer.current && listDensity.compact}>
		<div class="shell" class:adjacent>
			<Rail
				{meters}
				{actions}
				{tabList}
				{adjacent}
				bind:open={rail}
				bind:folded
				projects={ownProjects}
				labels={projectLabels}
				worktrees={nested}
				{epics}
				{roots}
				{working}
				{background}
				focused={atHome ? HOME : focused?.id}
				onfocus={focus}
				onreorder={reorder}
				onclose={(projectId) => closeProject(projectId)}
				ondelete={(projectId) => removeWorktree(projectId)}
				onworktree={(project) => (branching = project)}
				onmenu={freshen}
				onpick={pick}
				onicon={(project) => (iconProject = project)}
				{needs}
				{trunks}
				{attention}
				{list}
			/>
			{@render sidebarPanel()}
			{@render workspace()}
		</div>
		{#if !rail && !sidebar && hasSidebar}<Usage readings={usage} {codexResets} strip />{/if}
	</div>
	{#if themeBar.choice}{#await loadThemeBar() then { default: ThemeBar }}<ThemeBar choice={themeBar.choice} />{/await}{/if}
{/if}

<NewEntry bind:this={creator} oncreate={(id, _, path) => openFile(id, path, undefined, true)} />

{#snippet sharedChat(chat: Chat, active: boolean, focused: boolean)}
	{#if mountChat(chat, active)}
		{#await loadChatView() then { default: ChatView }}
			<ChatView
				bind:this={chatViews[chat.id]}
				{device}
				{chat}
				chats={allChats}
				movable={false}
				floatingNav={chat.owner !== DRAWER}
				onnewsession={threadOf(chat.id) ? () => homeView?.newSession() : undefined}
				onmoveproject={chat.owner === DRAWER ? () => (movingDrawerChat = chat.id) : undefined}
				onchat={openChat}
				onsource={openSource}
				items={itemsOf(chat.id)}
				opened={openSubagents[chat.id] ?? []}
				bind:scroller={transcripts[chat.id]}
				onopen={(path) => (openSubagents[chat.id] = path)}
				{active}
				{focused}
				{codexResets}
			/>
		{/await}
	{/if}
{/snippet}

<Drawer
	bind:this={drawer}
	bind:open={drawerOpen}
	{device}
	chats={drawerChats}
	chatView={sharedChat}
	status={chatStatus}
	{marks}
	onclosechat={closeChat}
	onrigs={() => openTabPicker(DRAWER)}
	onsetup={(agent, step) => (device.send({ type: `setup.${step}`, agent, projectId: focused?.id }), focused && drawer?.close())}
/>

{#if suggestInstall}
	{#await import('#lib/shell/InstallApp.svelte') then { default: InstallApp }}
		<InstallApp chrome={install === 'chrome'} />
	{/await}
{/if}

{#if movingDrawerChat}
	{#await loadMoveToProject() then { default: MoveToProject }}
		<MoveToProject {device} chatId={movingDrawerChat} chat={drawerChats.find(({ id }) => id === movingDrawerChat)}
			{projects} onclose={() => (movingDrawerChat = undefined)} />
	{/await}
{/if}

{#if phone && focused}
	{@const projectId = focused.id}
	<NewTab bind:open={starting} items={newTab(projectId)} />
{/if}

{#if focused}
	<Rename bind:this={renamer} projectId={renameOwner} onrename={(from, to) => retarget(renameOwner, from, to)} />
{/if}

{#if htmlPreview}
	<dialog bind:this={htmlDialog} class="html-preview" aria-label={htmlPreview.item.title} onclose={() => htmlPreview = undefined} {@attach (node) => { node.showModal(); }}>
		{#await loadHtml() then { default: Html }}
			<Html item={htmlPreview.item} onerror={htmlPreview.onerror} full onclose={() => htmlDialog?.close()} />
		{/await}
	</dialog>
{/if}

{#if device.connection === 'reconnecting'}
	<FloatingBar edge="top" tone="waiting" passive role="status"><span class="reconnecting"><WifiSlash /> Reconnecting…</span></FloatingBar>
{:else if movedTo}
	<FloatingBar edge="top" role="status" passive><span class="destination">Chat moved to {movedTo.label}</span></FloatingBar>
{:else if showReload && !settingsState.open && !(phone && (panel || drawerOpen))}
	{@render reloadNotice()}
{:else if cloudRecovery.current && !cloudRecovery.current.acknowledged && !(phone && (panel || drawerOpen))}
	<FloatingBar edge="top" tone="waiting" role="status" aria-label="Former Cloud Hosts" belowDialogs>
		<span>Former Cloud Hosts may still hold work or bill you.</span>
		<Button onclick={() => openSettings('cloud-hosts')}>Review</Button>
		<IconButton label="Dismiss" title="Settings › Cloud Hosts keeps these records" onclick={() => device.send({ type: 'cloud.recovery.acknowledge' })}><X /></IconButton>
	</FloatingBar>
{:else if terminalNotice && work && !(phone && (panel || drawerOpen))}
	<FloatingBar edge="top" role="status" aria-label="Terminals in Stampede Work" belowDialogs>
		<span>Terminals are now in New Tab, under Advanced.</span>
		<Button onclick={() => (device.send({ type: 'terminal.notice.acknowledge' }), openSettings('general'))}>Settings</Button>
		<IconButton label="Dismiss" onclick={() => device.send({ type: 'terminal.notice.acknowledge' })}><X /></IconButton>
	</FloatingBar>
{/if}

<Leader
	ontab={jump}
	onnew={openTabPicker}
	onterminal={openTerminal}
	onfiles={() => focused && openPalette('files')}
	onsearch={openSearch}
	onclose={closeActiveTab}
	ondrawer={() => drawer?.toggle()}
	onhome={toggleHome}
	onpalette={() => openPalette('all')}
	onrig={launch}
	onnext={next}
	onsplit={() => activeTab && move(activeTab, side === 'left' ? 'right' : 'left')}
/>

<Dialog
	bind:open={() => !!palette, (open) => !open && (palette = undefined)}
	bare
	wide={paletteWide}
	oncloseautofocus={finishTabSelection}
	title={{ all: 'Command Palette', files: 'Open File', history: 'History', tabs: 'New Tab' }[palette ?? 'all']}
>
	{#if palette === 'history'}
		{#if focused}
			{#key focused.id}
				{#await loadChatFinder() then { default: ChatFinder }}
					<ChatFinder
						label="Find a Chat or session"
						history
						search={searching(focused.id)}
						labels={projectLabels}
						status={chatStatus}
						{marks}
						{selectable}
						onchat={(chat) => ((afterPalette = () => attend(ownerKey(chat), chat.id)), (palette = undefined))}
						onsession={(session, query) => ((afterPalette = () => resume(session, query)), (palette = undefined))}
						bind:wide={paletteWide}
					/>
				{/await}
			{/key}
		{/if}
	{:else if palette}
		{#await loadPalette() then { default: Palette }}
			{#key palette}
				<Palette
					scope={palette}
					{projects}
					labels={projectLabels}
					{focused}
					actions={palette === 'tabs' ? tabActions : [...(tabTarget ? [{ label: 'New Terminal', icon: TerminalWindow, shortcut: 'Ctrl+Shift+T', run: () => ((afterPalette = () => openTerminal(tabTarget)), (palette = undefined)) }] : []), { label: 'Next needing attention', run: () => ((afterPalette = next), (palette = undefined)) }, { label: 'Automations', icon: Alarm, run: () => ((afterPalette = () => openAutomations()), (palette = undefined)) }, { label: 'Open config', icon: SlidersHorizontal, run: openConfig }, { label: 'Preview themes', icon: Swatches, run: () => ((afterPalette = previewThemes), (palette = undefined)) }]}
					chats={allChats.filter((chat) => !chat.closing)}
					status={chatStatus}
					{marks}
					{sessions}
					search={focused && searching(focused.id)}
					{selectable}
					onproject={(projectId) => (focus(projectId), (palette = undefined))}
					onrig={(launcher) => (launch(launcher), (palette = undefined))}
					onfile={(path) => focused && (openFile(focused.id, path), (palette = undefined))}
					onchat={(chat) => ((afterPalette = () => attend(ownerKey(chat), chat.id)), (palette = undefined))}
					onsession={(session, query) => ((afterPalette = () => resume(session, query)), (palette = undefined))}
					bind:wide={paletteWide}
				/>
			{/key}
		{/await}
	{/if}
</Dialog>

<Dialog bind:open={unfocused} title="Open a Project first" description="The config opens as a Tab in the Focused Project.">
	{#snippet actions()}
		<Button variant="primary" onclick={() => (unfocused = false)}>OK</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={automationsView.open} full={phone} wide title="Automations">
	{#await loadAutomations() then { default: Automations }}<Automations {visible} />{/await}
</Dialog>

<Dialog bind:open={integrationsView.open} full={phone} wide title="Home’s integrations">
	{#await loadIntegrations() then { default: Integrations }}<Integrations onrun={(terminalId) => ((integrationsView.open = false), attend(DRAWER, terminalId))} />{/await}
</Dialog>

<Dialog bind:open={memoryView.open} full={phone} wide title="What Home knows">
	{#await loadMemory() then { default: Memory }}<Memory onsource={(id) => ((memoryView.open = false), openSource(id))} />{/await}
</Dialog>

<Dialog bind:open={picking} full={phone} title="Open Project">
	{#await loadPicker() then { default: Picker }}
		<Picker {device} onopen={open} onlocate={() => ((picking = false), openSettings('projects'))} autofocus={false} />
	{/await}
</Dialog>

<Dialog bind:open={() => !!iconProject, (open) => !open && (iconProject = undefined)} full={phone} title="Change project icon">
	{#if iconProject}
		{#await loadProjectIconPicker() then { default: ProjectIconPicker }}
			<ProjectIconPicker project={iconProject} onclose={() => (iconProject = undefined)} />
		{/await}
	{/if}
</Dialog>

<Dialog
	bind:open={() => !!branching, (open) => !open && (branching = undefined)}
	title="New worktree"
	dismissible={!creatingWorktree}
	description={branching && `A branch of ${projectLabels.get(branching.id)}, checked out in its own worktree beside it.`}
>
	{#if branching}
		{#await loadNewWorktree() then { default: NewWorktree }}
			<NewWorktree
				project={branching}
				current={git.get(branching.id)?.branch}
				bind:creating={creatingWorktree}
				oncreate={(projectId) => ((creatingWorktree = false), (branching = undefined), focus(projectId))}
				oncancel={() => (branching = undefined)}
			/>
		{/await}
	{/if}
</Dialog>

<Dialog
	bind:open={() => !!closing, (open) => !open && (closing = undefined)}
	title="Discard unsaved changes?"
	description={closing && `${closing.path} has unsaved changes.`}
>
	{#snippet actions()}
		<Button onclick={() => (closing = undefined)}>Cancel</Button>
		<Button variant="primary" tone="danger" onclick={() => closing && closeFile(closing, true)}>Discard</Button>
	{/snippet}
</Dialog>

<Dialog
	bind:open={() => !!closingChat, (open) => !open && (closingChat = undefined)}
	title="Close {closingChat?.rig}?"
	description={closingTicket
		? `It holds ${closingTicket}. Closing the Chat stops its Agent and gives ${closingTicket} back to not started, keeping its worktree and session.`
		: `${closingWork}Closing the Chat stops its Agent and everything it started.${closingChat && threadOf(closingChat.id) ? ' Its Thread keeps the messages.' : ''}`}
>
	{#if closingChat}{#await loadStopping() then { default: Stopping }}<Stopping items={closingChat.running ?? []} />{/await}{/if}
	{#snippet actions()}
		<Button onclick={() => (closingChat = undefined)}>Cancel</Button>
		<Button variant="primary" onclick={() => closingChat && closeChat(closingChat, true)}>Close</Button>
	{/snippet}
</Dialog>

<Dialog
	bind:open={() => !!closingProject, (open) => !open && (closingProject = undefined)}
	title="Close {closingProject && projectLabels.get(closingProject)}?"
	description="Closing it stops these and everything they started."
>
	{#if closingProject}{#await loadStopping() then { default: Stopping }}<Stopping items={closingProject ? stopping(closingProject) : []} />{/await}{/if}
	{#snippet actions()}
		<Button onclick={() => (closingProject = undefined)}>Cancel</Button>
		<Button variant="primary" onclick={() => closingProject && closeProject(closingProject, true)}>Close</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={() => !!openError, (open) => !open && (openError = undefined)} title="Could not open Session" description={openError}>
	{#snippet actions()}
		<Button variant="primary" onclick={() => (openError = undefined)}>OK</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={() => !!terminalError, (open) => !open && (terminalError = undefined)} title="Could not open Terminal" description={terminalError}>
	{#snippet actions()}
		<Button variant="primary" onclick={() => (terminalError = undefined)}>OK</Button>
	{/snippet}
</Dialog>

{#if closingTerminal}
	{#await loadCloseTerminal() then { default: CloseTerminal }}
		<CloseTerminal bind:terminal={closingTerminal} onclose={(terminal) => closeTab(ownerKey(terminal), terminal.id, true)} />
	{/await}
{/if}

{#snippet losses(group: Losses, singular: string, plural: string)}
	{#if group.count}
		<div>
			<strong>{group.count} {group.count === 1 ? singular : plural}</strong>
			{#each group.examples as example}
				<code>{example}</code>
			{/each}
			{#if group.count > group.examples.length}
				<span>and {group.count - group.examples.length} more</span>
			{/if}
		</div>
	{/if}
{/snippet}

<Dialog
	bind:open={() => !!deletion, (open) => !open && (deletion = undefined)}
	dismissible={!deleting}
	title={deletion?.warning ? 'Delete worktree?' : 'Could not delete worktree'}
>
	{#if deletion?.error}<p class="deletion-error" role="alert">{deletion.error}</p>{/if}
	{#if deletion?.warning && 'path' in deletion.warning}
		{@const warning = deletion.warning}
		<div class="losses">
			{#if deletion.changed}<strong role="alert">The worktree changed. Review the losses again.</strong>{/if}
			<code>{warning.path}</code>
			{#if warning.branch}
				<div>Deleting this checkout also deletes the branch <strong>{warning.branch}</strong>.</div>
			{:else}
				<div>All branches will be kept.</div>
			{/if}
			{@render losses(warning.commits, 'commit at risk', 'commits at risk')}
			{@render losses(warning.files, 'uncommitted change', 'uncommitted changes')}
			{@render losses(warning.ignored, 'ignored file', 'ignored files')}
		</div>
	{/if}
	{#snippet actions()}
		{#if deletion?.warning}
			<Button disabled={deleting} onclick={() => (deletion = undefined)}>Cancel</Button>
			<Button variant="primary" tone="danger" disabled={deleting} onclick={() => deletion && removeWorktree(deletion.projectId, deletion.warning)}>{deleting ? 'Deleting…' : 'Delete'}</Button>
		{:else}
			<Button variant="primary" onclick={() => (deletion = undefined)}>OK</Button>
		{/if}
	{/snippet}
</Dialog>

<style>
	.destination { overflow-wrap: anywhere; }

	.deletion-error {
		white-space: pre-wrap;
	}

	.losses, .deletion-error {
		overflow-wrap: anywhere;
	}

	.losses {
		display: grid;
		gap: var(--space-3);
		line-height: 1.5;
	}

	.losses code {
		display: block;
		color: var(--muted-fg);
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
		white-space: pre-wrap;
	}

	.html-preview {
		inset: 0;
		width: 100%;
		max-width: none;
		height: 100%;
		max-height: none;
		margin: 0;
		padding: 0;
		overflow: hidden;
		border: 0;
		background: var(--surface-1);
		color: var(--color-fg);
	}

	.desktop {
		display: flex;
		flex-direction: column;
		height: 100dvh;
		background: var(--canvas);
	}

	.shell {
		isolation: isolate;
		display: flex;
		flex: 1;
		min-height: 0;
	}

	/* Paints the rail last: Chrome checks everything painted after a moving status mark for overlap, on every hover. */
	.shell > :global(.rail) {
		z-index: 1;
	}

	.shell.adjacent {
		background: color-mix(in lab, var(--chrome) 65%, var(--color-bg));
	}

	.shell > main {
		margin: var(--gutter);
		border: var(--border-width) solid var(--pane-border);
		border-radius: var(--radius-xl);
		background: var(--color-bg);
		overflow: hidden;
	}

	/* Fills the page instead of 100dvh, which phone browsers can report taller than the page and so make it scroll. */
	.phone {
		position: absolute;
		inset: 0;
		display: flex;
		flex-direction: column;
		background: var(--surface-2);
	}

	header {
		display: flex;
		flex: none;
		align-items: center;
		gap: var(--space-1);
		padding: var(--space-1);
	}

	.home-icon {
		width: var(--control-min);
	}

	.mark-tile {
		display: grid;
		width: var(--control-min);
		height: var(--control-min);
		border-radius: var(--radius-md);
		font-family: var(--font-ui);
		overflow: hidden;
	}

	h1 {
		display: flex;
		flex: 1;
		flex-direction: column;
		justify-content: center;
		min-width: 0;
		min-height: var(--target-min);
		margin: 0;
		padding-left: var(--space-1);
		font-size: var(--font-size-lg);
		line-height: 1.2;
	}

	.name,
	.branch,
	.host {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.branch,
	.host {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-weight: 400;
	}

	.page {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-height: 0;
		border-top: var(--border-width) solid var(--pane-border);
		border-radius: var(--radius-xl) var(--radius-xl) 0 0;
		background: var(--color-bg);
		overflow: hidden;
	}

	.sheet-header {
		display: flex;
		flex: none;
		align-items: center;
		gap: var(--space-1);
		padding: var(--space-2) var(--space-2) 0 var(--space-4);
	}

	.sheet-header h2 {
		display: flex;
		flex: 1;
		align-items: baseline;
		gap: var(--space-2);
		min-width: 0;
		margin: 0;
		font-size: var(--font-size-lg);
	}

	main {
		display: grid;
		flex: 1;
		grid-template-rows: auto minmax(0, 1fr);
		grid-template-columns: minmax(0, 1fr);
		min-width: 0;
		min-height: 0;
	}

	.strip {
		display: flex;
		grid-row: 1;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
		padding: 0 var(--space-2);
		border-bottom: var(--border-width) solid var(--border);
		background: var(--color-bg);
		user-select: none;
		container-type: inline-size;
	}

	@container (width < 36rem) {
		.new-document {
			display: none;
		}
	}

	.strip :global(.controls:has(+ .trigger))::after {
		content: '';
		flex: none;
		align-self: center;
		width: var(--border-width);
		height: 1.15em;
		margin-left: var(--space-1);
		background: var(--border);
	}

	main.bottom {
		grid-template-rows: minmax(0, 1fr) auto;
	}

	.bottom .strip {
		grid-row: 2;
		padding-bottom: var(--space-2);
		border-top: var(--border-width) solid var(--border);
		border-bottom: none;
	}

	.divider {
		position: relative;
		z-index: 1;
		grid-row: 1 / -1;
		grid-column: 2;
		background: var(--border);
		cursor: col-resize;
		touch-action: none;
	}

	.divider::before {
		content: '';
		position: absolute;
		inset: 0 calc(-1 * var(--space-1));
	}

	.tablist-wrap {
		position: relative;
		display: flex;
		flex: 0 1 auto;
		align-self: stretch;
		min-width: 0;
	}

	.tablist-wrap::before,
	.tablist-wrap::after {
		content: '';
		position: absolute;
		z-index: 1;
		top: 0;
		bottom: 0;
		width: 1.5rem;
		pointer-events: none;
		opacity: 0;
	}

	.tablist-wrap::before {
		left: 0;
		background: linear-gradient(to right, var(--color-bg), transparent);
	}

	.tablist-wrap::after {
		right: 0;
		background: linear-gradient(to left, var(--color-bg), transparent);
	}

	.tablist-wrap:global([data-fade-start])::before,
	.tablist-wrap:global([data-fade-end])::after {
		opacity: 1;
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
		overflow-y: hidden;
		scrollbar-width: none;
	}

	.fill {
		flex: 1;
	}

	.separator {
		flex: none;
		align-self: center;
		width: var(--border-width);
		height: 1.25em;
		margin-inline: var(--space-1);
		background: var(--border-strong);
	}

	/* Quiets the unfocused Split's active Tab so focus reads without colour noise. */
	main:not(.bottom) .strip:not(.current) :global([role='tab'][aria-selected='true']) {
		--pill: var(--surface-1);
		color: color-mix(in oklab, var(--color-fg) 55%, var(--muted-fg));
		font-weight: 400;
	}

	.bottom [role='tablist'] {
		min-height: 0;
		overscroll-behavior-x: contain;
		touch-action: pan-x;
	}

	.tabs {
		display: grid;
		grid-row: 2;
		grid-column: 1 / -1;
		grid-template-rows: minmax(0, 1fr);
		grid-template-columns: subgrid;
	}

	/* Let each side span the main grid rows its strip leaves free. */
	.tabs.uneven {
		display: contents;
	}

	.uneven .zones {
		grid-row: 1 / -1;
	}

	.bottom .tabs {
		grid-row: 1;
	}

	.view {
		grid-row: 1;
		min-width: 0;
	}

	.zones {
		position: relative;
		z-index: 2;
		display: flex;
		grid-row: 1;
		grid-column: 1 / -1;
		gap: var(--space-2);
		padding: var(--space-2);
		pointer-events: none;
	}

	.zone {
		flex-basis: 0;
		border: 2px dashed var(--border);
		border-radius: var(--radius-md);
		transition:
			background var(--dur-fast),
			border-color var(--dur-fast);
	}

	.zone.over {
		border-color: var(--color-fg);
		background: color-mix(in oklab, var(--color-fg) 8%, transparent);
	}

	.empty {
		grid-row: 1;
		grid-column: 1 / -1;
		align-self: center;
		justify-self: center;
		position: relative;
		width: min(36rem, 100%);
		max-height: 100%;
		padding: var(--space-6);
		box-sizing: border-box;
		overflow: hidden auto;
	}

	.empty h2 {
		margin: 0;
		font: var(--font-title);
	}

	.lede {
		margin: var(--space-2) 0 var(--space-6);
		color: var(--muted-fg);
	}

	.brand {
		display: flex;
		align-items: center;
		gap: var(--space-3);
		margin-bottom: var(--space-10);
		font: 600 var(--font-size-xl) var(--font-ui);
	}

	.edition {
		color: var(--accent);
		font-weight: 400;
	}

	.reconnecting {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		white-space: nowrap;
	}

	.reconnecting :global(svg) {
		color: var(--status-waiting);
	}

	.ended {
		display: flex;
		flex: none;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2) var(--space-3);
		padding: var(--space-2) var(--space-3);
		border-bottom: var(--border-width) solid var(--border);
		background: var(--surface-1);
		color: var(--muted-fg);
	}

	.message {
		display: inline-flex;
		flex: 1 1 16rem;
		align-items: center;
		gap: var(--space-2);
	}

	.message :global(svg) {
		flex: none;
	}

	.choices {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
