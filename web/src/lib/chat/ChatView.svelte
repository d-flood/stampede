<script lang="ts" module>
	/** The item at the top edge of a transcript and how far from that edge it starts. */
	type Spot = { item: number; offset: number };
	/** Where each unmounted Chat was scrolled, unless it was following the bottom. */
	const savedScrolls = new Map<string, Spot>();

	export function forgetChatScroll(chatId: string) {
		savedScrolls.delete(chatId);
	}
</script>

<script lang="ts">
	import { automations, reports as readReports, type Report } from '#lib/automations.svelte.ts';
	import { sessionKey } from '#lib/shell/session-search.svelte.ts';
	import { assistantOfThread, cancelSummary, discardDirected, earlierSessions, linkedById, linkedChat, linkedStatus, originOf, projectLinks, threadOf } from '#lib/assistants.svelte.ts';
	import ChatComposer from '#lib/chat/ChatComposer.svelte';
	import Directing from '#lib/chat/Directing.svelte';
	import EarlierSessions from '#lib/chat/EarlierSessions.svelte';
	import LinkedChats from '#lib/chat/LinkedChats.svelte';
	import EmptyChat from '#lib/chat/EmptyChat.svelte';
	import FilePreview from '#lib/chat/FilePreview.svelte';
	import Activity from '#lib/chat/Activity.svelte';
	import { conversation, conversationId, same, subagents as flatten, type Placed } from '#lib/chat/agents.ts';
	import { attach, detach } from '#lib/chat/attachment.svelte.ts';
	import { newerVersion } from '#lib/toolkit.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import Select from '#lib/ui/Select.svelte';
	import Queued, { type Waiting } from '#lib/chat/Queued.svelte';
	import Unread from '#lib/chat/Unread.svelte';
	import Rewind from '#lib/chat/Rewind.svelte';
	import MessageNav from '#lib/chat/MessageNav.svelte';
	import RequestCard from '#lib/chat/RequestCard.svelte';
	import SideQuestions from '#lib/chat/SideQuestions.svelte';
	import { commands, isWait, unmatchedRunning, type Shell as Tracked } from '#lib/chat/shells.ts';
	import Todos from '#lib/chat/Todos.svelte';
	import Tray from '#lib/chat/Tray.svelte';
	import Workflow from '#lib/chat/Workflow.svelte';
	import Handoff from '#lib/chat/Handoff.svelte';
	import { landings, mark, matcher, says } from '#lib/chat/landing.ts';
	import { listOptions, type Options } from '#lib/chat/options.ts';
	import { latestPage, loadedFrom } from '#lib/chat/pages.ts';
	import { canMove } from '#lib/chat/MoveToProject.svelte';
	import FolderSimple from '~icons/ph/folder-simple';
	import MoveToWorktree from '#lib/chat/MoveToWorktree.svelte';
	import Prompt from '#lib/chat/Prompt.svelte';
	import SubagentHeader from '#lib/chat/SubagentHeader.svelte';
	import Text from '#lib/chat/Text.svelte';
	import Transcript from '#lib/chat/Transcript.svelte';
	import { logos } from '#lib/chat/sessions.ts';
	import { agentNames, effortChoice, modes, rigs as configured, runsOn } from '#lib/config.svelte.ts';
	import { ownerKey, type Answer, type Builtin, type Chat, type Choice, type Device, type Ended, type Image, type Item, type Request, type ResetCredits, type ServerMessage, type Setting, type Settings, type Subagent } from '#lib/device.svelte.ts';
	import { assistantOf, projectOf } from '#lib/owner.ts';
	import type { Cursor } from '#lib/files.svelte.ts';
	import { form } from '#lib/form.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import { basename, isAbsolute, join, projectRelative } from '#lib/paths.ts';
	import { fileLink, sourceLink } from '#lib/links.ts';
	import { afterPaint, painted, warm } from '#lib/paint.svelte.ts';
	import { turns, type Made } from '#lib/snapshots.ts';
	import { keep as keepCanvas } from '#lib/artifacts.ts';
	import { onMount, tick, untrack } from 'svelte';
	import { on } from 'svelte/events';
	import { prefersReducedMotion } from 'svelte/motion';
	import { fade } from 'svelte/transition';
	import ArrowDown from '~icons/ph/arrow-down';
	import GitBranch from '~icons/ph/git-branch';
	import GitFork from '~icons/ph/git-fork';
	import Plus from '~icons/ph/plus';

	let { device, chat, chats, movable = true, onmoveproject, onchat, onsource, onthread, onnewsession, items, opened, onopen, active, floatingNav = false, focused = false, project, root, branch, changes = 0, onchanges, codexResets = null, ondiff, onfile, onartifact, scroller = $bindable() }: { device: Device; chat: Chat; chats: Chat[]; movable?: boolean; onmoveproject?(): void; onchat(chat: Chat): void; /** Opens the conversation a source link names. */ onsource?(id: string): void; /** Shows an Assistant's Thread. */ onthread?(id: string): void; /** Starts the next Session of the Thread this Chat holds. */ onnewsession?(): void; items: Item[]; opened: string[]; onopen(path: string[]): void; active: boolean; floatingNav?: boolean; focused?: boolean; project?: string; root?: string; branch?: string; changes?: number; onchanges?(): void; codexResets?: ResetCredits | null; ondiff?(path: string): void; onfile?(path: string, cursor?: Cursor): void; onartifact?(path: string): void; scroller?: HTMLElement | null } =
		$props();

	const causes: Record<Ended, string> = {
		aged: "Claude Code deleted this Session's history for age",
		cloud: 'Its Cloud Host was destroyed',
		missing: "Its Agent no longer has this Session's history"
	};
	const owner = $derived(ownerKey(chat));
	const ownProject = $derived(projectOf(chat));
	/** A Thread keeps one Chat, so nothing branches from it. */
	const branching = $derived(!assistantOf(owner));
	const thread = $derived(threadOf(chat.id));
	const defaultRig = $derived(thread?.default ? assistantOfThread(thread.id)?.defaultRig : undefined);
	const switching = $derived(!!defaultRig && defaultRig !== chat.rig);
	const copied = $derived(thread?.copied?.filter(({ current }) => current) ?? []);
	const earlier = $derived(thread && earlierSessions(thread, chat));
	const session = $derived(chat.agentSession && chat.sessionStore ? sessionKey({ key: { agent: chat.agent, store: chat.sessionStore, sessionId: chat.agentSession } }) : '');
	const reported = $derived(automations().reported);
	let reports = $state.raw<Report[]>([]);
	$effect(() => {
		void session;
		if (!active || !reported) return;
		let stale = false;
		readReports(chat.id).then((found) => !stale && (reports = found), () => {});
		return () => (stale = true);
	});
	/** Reports by the Session they arrived in. One that arrived before any goes above the first. */
	const placed = $derived.by(() => {
		const before = earlier?.sessions.map((link) => sessionKey(link)) ?? [];
		const placed = new Map<string, (Report & { after: number })[]>();
		for (const report of reports) {
			const own = report.session ? sessionKey({ key: report.session }) : before[0];
			const at = own && before.includes(own) ? own : session;
			placed.set(at, [...(placed.get(at) ?? []), { ...report, after: report.after ?? Infinity }]);
		}
		return placed;
	});
	const lasting = $derived(thread?.temporary ? `Temporary Thread. Home brings no memories here and keeps none, but ${agentNames[chat.agent]} and your History keep the conversation.` : undefined);
	function typed(item: Extract<Item, { kind: 'user' }>) {
		if (item.template === 'directed' || item.template === 'summary') return item.text.slice(item.text.indexOf('\n') + 1);
		const text = item.template === 'render-errors' ? item.text.replace(/^\/render-errors /, '') : item.text;
		return item.template === 'render-errors' || item.template === 'continued' ? text.replace(/^\/continued(?: |$)/, '') : text;
	}

	type ItemSummary = {
		subagents: Placed[];
		allCommands: Tracked[];
		history: string[];
		shelling: boolean;
		prompt: number;
		sent: number;
	};
	let prevSummaryItems: Item[] = [];
	let prevSummary: ItemSummary = { subagents: [], allCommands: [], history: [], shelling: false, prompt: -1, sent: 0 };
	const summary = $derived.by((): ItemSummary => {
		const list = items;
		const structural = (item: Item) => item.kind === 'user' || item.kind === 'shell' || item.kind === 'command' || item.kind === 'subagent';
		// Fast path: when only trailing non-structural text/thinking/tools/edit/notice items change, reuse summary.
		if (prevSummaryItems.length > 0 && list.length >= prevSummaryItems.length && list[0] === prevSummaryItems[0]) {
			const minLen = prevSummaryItems.length;
			let samePrefix = 0;
			while (samePrefix < minLen && list[samePrefix] === prevSummaryItems[samePrefix]) samePrefix++;
			if (samePrefix === minLen && list.length === minLen) {
				return prevSummary;
			}
			let touched = false;
			for (let i = samePrefix; i < minLen; i++) if (structural(prevSummaryItems[i])) { touched = true; break; }
			if (!touched) for (let i = samePrefix; i < list.length; i++) if (structural(list[i])) { touched = true; break; }
			if (!touched) {
				if (list.length === minLen && samePrefix === minLen - 1) prevSummaryItems[minLen - 1] = list[minLen - 1];
				else prevSummaryItems = list.slice();
				return prevSummary;
			}
		}
		const historyRaw: string[] = [];
		let shelling = false;
		let prompt = -1;
		let sent = 0;
		for (let index = 0; index < list.length; index++) {
			const item = list[index];
			if (item.kind === 'user') {
				prompt = index;
				sent++;
				const text = typed(item);
				if (text) historyRaw.push(text);
			} else if (item.kind === 'shell') {
				if (item.status === 'running') shelling = true;
				if (item.command) historyRaw.push(`!${item.command}`);
			}
		}
		const next: ItemSummary = {
			subagents: flatten(list),
			allCommands: commands(list),
			history: [...new Set(historyRaw.reverse())].reverse(),
			shelling,
			prompt,
			sent
		};
		prevSummaryItems = list.slice();
		prevSummary = next;
		return next;
	});

	const subagents = $derived(summary.subagents);
	const allCommands = $derived([
		...unmatchedRunning(summary.allCommands, chat.running, subagents.map(({ subagent }) => subagent.activity)),
		...summary.allCommands.filter(({ owner, item }) => owner !== 'Main' || !isWait(item, chat.activity))
	]);
	const shell = $derived(chat.background ? allCommands.findLast(({ item }) => item.status === 'running')?.item.command : undefined);
	const calls = $derived(conversation(subagents, opened));
	const selected = $derived(calls.find(({ path }) => same(path, opened))?.subagent);
	const current = $derived(calls.at(-1)?.subagent);
	const trail = $derived(subagents.filter(({ path }) => path.length < opened.length && same(path, opened.slice(0, path.length))));
	const source = $derived(chats.find(({ id }) => id === (chat.handoffFrom ?? chat.forkedFrom)));
	const handoffs = $derived(chats.filter(({ handoffFrom }) => handoffFrom === chat.id));
	const origin = $derived(originOf(chat));
	const starter = $derived(chats.find(({ id }) => id === origin?.starter?.chatId));
	const group = $derived(thread ?? projectLinks(chat.id));
	let unsent = $state<string>();
	const act = (action: Promise<void>) => {
		unsent = undefined;
		action.catch((error: Error) => (unsent = error.message));
	};
	const waiting = $derived<Waiting[]>([
		...(origin?.linked.directions ?? []).filter(({ state }) => state !== 'asking').map(({ id, from, text, state, problem }) => ({
			id, text, problem, label: state === 'uncertain' ? `May have arrived from ${from}` : `Queued from ${from}`, cancel: state === 'uncertain' ? 'Dismiss' : 'Discard message', oncancel: () => act(discardDirected(origin!.linked.id, id))
		})),
		...(group?.summaries ?? []).map(({ id, request, linked, uncertain, problem }) => {
			const blocked = linked.flatMap((id) => {
				const member = linkedById(id)?.linked;
				return member && linkedStatus(member, linkedChat(member, chats)).tone === 'waiting' ? [member.title] : [];
			});
			const names = new Intl.ListFormat('en').format(blocked);
			return { id, text: request, problem: problem ?? (blocked.length ? `${names} ${blocked.length > 1 ? 'need' : 'needs'} you first.` : undefined), label: uncertain ? 'May have been asked already' : `Asked once ${linked.length === 1 ? 'its Linked Chat settles' : `${linked.length === 2 ? 'both' : `all ${linked.length}`} Linked Chats settle`}`, cancel: uncertain ? 'Dismiss' : 'Cancel summary', oncancel: () => act(cancelSummary(id)) };
		})
	]);
	const forks = $derived(chats.filter(({ forkedFrom }) => forkedFrom === chat.id));
	let ended = $state(true);
	let forkError = $state('');
	let forkFailed = $state(false);
	let failedTitle = $state('Could not fork');
	const saved = untrack(() => savedScrolls.get(chat.id));
	const attachment = untrack(() => attach(device, chat.id, saved?.item ?? (landings.has(chat.id) ? chat.landing?.item : undefined)));
	const attached = $derived(attachment.attached);
	const empty = $derived(attached && !items.length && !earlier?.sessions.length && !chat.queued.length && !chat.unread?.length && !chat.settingChanges?.length && !reports.length);
	const capabilities = $derived(thread?.default ? {
		...attachment.capabilities,
		compacts: false,
		commands: attachment.capabilities.commands.filter(({ name }) => !['clear', 'new', 'reset', 'compact'].includes(name))
	} : attachment.capabilities);
	let attending = $state<string>();
	const request = $derived(attachment.requests.find(({ subagent }) => subagent && subagent === attending) ?? attachment.requests[0]);
	const asker = $derived(request?.subagent && subagents.find(({ subagent }) => subagent.id === request.subagent)?.subagent.task);
	let card = $state<RequestCard>();
	let composer = $state<ChatComposer>();
	let transcript = $state<Transcript>();

	export function reveal(item: number, land: (node: HTMLElement) => void) {
		restoring = false;
		transcript?.reveal(item, land);
	}

	export function hasTransientState() {
		return !!request || attachment.side.thread.some(({ state }) => state === 'asking') || !!composer?.hasImages() || !!transcript?.hasInteracted();
	}

	let unmark: (() => void) | undefined;
	let pinMain: ((bottom: boolean) => void) | undefined;
	const loaded = $derived(loadedFrom(items));
	let spot = saved;
	let restoring = $state(!!saved);

	$effect(() => {
		if (!restoring || !active || selected || !items.length || !transcript || spot!.item < loaded) return;
		const { item, offset } = spot!;
		let current = true;
		let laidOut: ResizeObserver | undefined;
		const place = (node: Element, offset: number) => {
			if (scroller) scroller.scrollTop += node.getBoundingClientRect().top - scroller.getBoundingClientRect().top - offset;
		};
		untrack(() => transcript!.reveal(Math.min(item, items.length - 1), (node) => {
			if (!current || !restoring) return;
			// A skipped turn only has a placeholder height, so bring it into view and place its item once that has a real size.
			place(node.closest('.turn')!, 0);
			laidOut = new ResizeObserver(() => {
				laidOut!.disconnect();
				if (!restoring) return;
				place(node, offset);
				restoring = false;
			});
			laidOut.observe(node);
		}));
		return () => {
			current = false;
			laidOut?.disconnect();
		};
	});

	$effect(() => {
		const landing = chat.landing;
		if (!landings.has(chat.id) || !chat.dormant || landing?.item === undefined || !active || !attached || !items.length || !scroller || landing.item < loaded) return;
		const pattern = landing.query ? matcher(landing.query) : undefined;
		// Looking for another match needs every message.
		if (loaded && pattern && !says(items[landing.item], pattern)) return;
		landings.delete(chat.id);
		untrack(() => land(landing.item!, landing.query));
	});

	$effect(() => {
		if (!chat.dormant) unmark?.();
	});

	$effect(() => () => unmark?.());

	/** Scrolls to the message a search found and highlights its terms, or to the first message that still has them. */
	function land(item: number, query?: string) {
		const pattern = query ? matcher(query) : undefined;
		const fallback = pattern && !says(items[item], pattern) ? items.findIndex((entry) => says(entry, pattern)) : -1;
		const target = fallback >= 0 ? fallback : item;
		if (target >= items.length) return;
		transcript?.reveal(target, (node) => {
			if (!scroller) return;
			const marked = pattern ? mark(node, pattern) : undefined;
			marked?.ranges[0]?.startContainer.parentElement?.closest('details')?.setAttribute('open', '');
			const view = scroller.getBoundingClientRect();
			const box = node.getBoundingClientRect();
			const first = marked?.ranges[0]?.getBoundingClientRect();
			pinMain?.(false);
			const anchor = box.height > view.height * 0.6 && first ? first.top - view.height / 3 : box.top - view.height / 6;
			scroller.scrollTop += anchor - view.top;
			if (!marked) return;
			const observer = new IntersectionObserver(([entry]) => !entry.isIntersecting && scroller?.getClientRects().length && unmark?.(), { root: scroller });
			observer.observe(node);
			unmark = () => {
				observer.disconnect();
				marked.clear();
				unmark = undefined;
			};
		});
	}
	const live = $derived(device.connection === 'connected');
	let handoff = $state<Handoff>();
	let mover = $state<MoveToWorktree>();
	const onhandoff = $derived(thread?.default ? undefined : onnewsession ?? (!chat.locationError && handoff?.enabled('handoff') ? () => handoff?.show({ mode: 'handoff' }) : undefined));
	const branches = $derived(chat.locationError ? [] : !branching ? (onnewsession ? [{ label: 'New Session…', icon: Plus, disabled: !live, onselect: onnewsession }] : []) : [
		{ label: 'New Chat from here…', icon: GitFork, disabled: !handoff?.enabled(), onselect: () => handoff?.show() },
		...(onmoveproject ? [{ label: 'Move to Project…', icon: FolderSimple, disabled: !canMove(chat, device), onselect: onmoveproject }] : movable ? [{ label: 'Move to new worktree…', icon: GitBranch, disabled: !mover?.enabled(), onselect: () => mover?.show() }] : [])
	]);
	const history = $derived(summary.history);
	const shelling = $derived(summary.shelling);
	const agent = $derived(chat.agent === 'claude-code' ? 'Claude' : agentNames[chat.agent]);
	let rewinding = $state(false);
	let preview = $state<{ path: string; line?: number; anchor: DOMRect }>();
	let rewindTarget = $state<number>();
	let restorable = $state.raw(new Map<number, number>());
	let made = $state.raw(new Map<number, Made[]>());
	let snapshotted = $state(0);
	const prompt = $derived(summary.prompt);
	const verifiedProject = $derived(chat.locationError ? undefined : ownProject);
	$effect(() => {
		void verifiedProject;
		restorable = new Map();
		made = new Map();
		rewinding = false;
		preview = undefined;
	});
	$effect(() => {
		if (!active || prompt < 0 || !verifiedProject) return;
		void snapshotted;
		const projectId = verifiedProject;
		const chatId = chat.id;
		let current = true;
		const load = () => {
			if (current) turns(projectId, chatId).then((found) => current && ({ restorable, made } = found), () => {});
		};
		if (warm()) load();
		else afterPaint(load);
		return () => (current = false);
	});
	const rewindUnavailable = $derived.by(() => {
		if (chat.locationError) return chat.locationError;
		if (!live) return 'Reconnect to rewind.';
		if (!attached) return 'Loading the conversation…';
		if (chat.queued.length) return 'Cancel queued messages before rewinding.';
		if (chat.status !== 'done') return 'Wait for the current turn to finish, or interrupt first.';
		if (shelling) return 'Wait for running commands to finish, or interrupt first.';
		if (subagents.some(({ subagent }) => subagent.status !== 'done')) return 'Wait for subagents to finish, or interrupt first.';
	});
	const newer = $derived(
		live && chat.status === 'done' && !chat.dormant && !chat.closing && !chat.background && !chat.locationError && !chat.queued.length && !chat.unread?.length
			? newerVersion(chat.agent, chat.agentVersion)
			: undefined
	);
	let choosing = $state(false);
	let token = $state('');
	const checkout = $derived(chat.recovery?.find((option) => option.token === token));

	function recover() {
		if (!checkout) return;
		device.send({ type: 'chat.recover', chatId: chat.id, token, fork: checkout.fork });
		choosing = false;
	}

	const resumable = $derived(!chat.recovery && !!chat.dormant && !chat.ended && !chat.gone);
	const continuable = $derived(!chat.recovery && !!chat.dormant && (!!chat.ended || !!chat.gone));
	const targets = $derived(configured().filter(({ agent }) => runsOn(agent)));
	let chosenTarget = $state<string>();
	const target = $derived(targets.find(({ name }) => name === chosenTarget) ?? targets.find(({ agent }) => agent === chat.agent) ?? targets[0]);
	const picker = $derived(
		continuable
			? { rigs: targets.map(({ name, agent }) => ({ label: name, icon: logos[agent] })), current: target ? targets.indexOf(target) : -1, onpick: (index: number) => (chosenTarget = targets[index].name) }
			: resumable && !thread?.default && chat.rigs
				? { rigs: chat.rigs.map((label) => ({ label, icon: logos[chat.agent] })), current: chat.rigs.indexOf(chat.rig), onpick: (index: number) => device.send({ type: 'chat.rig', chatId: chat.id, rig: chat.rigs![index] }) }
				: undefined
	);

	let continuing: { text: string; images: Image[] } | undefined;

	function continueWith(text: string, images: Image[], index?: number) {
		if (!target) return;
		continuing = index === undefined ? { text, images } : undefined;
		device.send({ type: 'chat.continue', chatId: chat.id, rig: target.name, index, text, images });
	}
	let listing = $state.raw<{ rig: string; options: Options }>();
	const options = $derived(listing?.rig === chat.rig ? listing.options : undefined);
	const settings = $derived<Settings>(resumable ? { ...chat.settings, model: chat.settings.model ?? options?.settings?.model ?? 'default', effort: chat.settings.effort ?? options?.settings?.effort } : chat.settings);
	const choices = $derived<Record<Setting, Choice[]>>(
		resumable
			? {
					model: options?.models.map(({ value, label, detail }) => ({ value, label, detail })) ?? [{ value: 'default', label: 'Default model' }],
					effort: (options?.models.find(({ value }) => value === settings.model)?.efforts ?? []).map((value) => effortChoice(chat.agent, value)),
					speed: [],
					ultracode: [],
					mode: modes(chat.agent).filter(({ available }) => available).map(({ value, label }) => ({ value, label }))
				}
			: {
					model: capabilities.models.map((choice) => (typeof choice === 'string' ? { value: choice, label: choice } : choice)),
					effort: capabilities.efforts.map((value) => effortChoice(chat.agent, value)),
					speed: capabilities.speeds,
					ultracode: capabilities.ultracode ? ['off', 'on'].map((value) => ({ value, label: value })) : [],
					mode: capabilities.modes.filter((choice) => !modes(chat.agent).some((mode) => mode.value === choice.value && !mode.available))
				}
	);

	function reach() {
		if (!resumable || options) return;
		const rig = chat.rig;
		listOptions(chat.agent, rig).then((options) => (listing = { rig, options }), () => {});
	}

	$effect(() => {
		if (active && attached) painted(chat.id);
	});

	onMount(() => {
		const unlisten = device.listen({ message });
		return () => {
			unlisten();
			detach(device, chat.id);
		};
	});

	function message(message: ServerMessage) {
		switch (message.type) {
			case 'chat.sent':
				if (message.chatId === chat.id && active && !selected) jumpToLatest();
				break;
			case 'chat.items':
				if (message.chatId === chat.id && opened.length) expand(opened, latestPage(message));
				break;
			case 'chat.item':
				if (message.chatId === chat.id && opened.length === 1 && selected && joins(message.item, selected)) device.send({ type: 'chat.expand', chatId: chat.id, index: message.index });
				break;
			case 'snapshots.changed':
				if (ownProject && message.projectId === ownProject) snapshotted++;
				break;
			case 'chat.unqueued':
				if (message.chatId === chat.id) composer?.restore(message.text, message.images);
				break;
			case 'chat.created':
				if (message.chat.forkedFrom === chat.id) continuing = undefined;
				break;
			case 'chat.restart.error':
				if (message.chatId !== chat.id) break;
				failedTitle = 'Could not restart';
				forkError = message.error;
				forkFailed = true;
				break;
			case 'chat.fork.error':
			case 'chat.continue.error':
				if (message.chatId !== chat.id) break;
				if (message.type === 'chat.continue.error' && continuing) {
					composer?.restore(continuing.text, continuing.images);
					continuing = undefined;
				}
				failedTitle = message.type === 'chat.fork.error' ? 'Could not fork' : 'Could not continue';
				forkError = message.error;
				forkFailed = true;
				break;
		}
	}

	function answer(request: Request, answer: Answer) {
		const images = 'responses' in answer && !('images' in answer) ? composer?.take() : undefined;
		device.send({ type: 'chat.answer', chatId: chat.id, requestId: request.id, answer: images?.length ? { ...answer, images } : answer });
	}

	function joins(item: Item, row: Subagent) {
		return item.kind === 'subagent' && !!item.elided && conversationId(item) === conversationId(row);
	}

	function expand(path: string[], list = items) {
		const top = list.find((item) => item.kind === 'subagent' && item.id === path[0]);
		if (top?.kind !== 'subagent') return;
		list.forEach((item, index) => {
			if (item === top || (path.length === 1 && joins(item, top))) device.send({ type: 'chat.expand', chatId: chat.id, index });
		});
	}

	function open(path: string[]) {
		if (path.length) expand(path);
		onopen(path);
	}

	async function attend(subagent: string) {
		onopen([]);
		attending = subagent;
		await tick();
		card?.focus();
	}

	const keeping = new Set<string>();
	const onkeep = $derived(onartifact && ownProject ? keep : undefined);

	async function keep(canvas: string) {
		if (!ownProject || keeping.has(canvas)) return;
		keeping.add(canvas);
		try {
			onartifact?.(await keepCanvas(ownProject, canvas));
		} catch (cause) {
			failedTitle = 'Could not keep in Project';
			forkError = cause instanceof Error ? cause.message : String(cause);
			forkFailed = true;
		} finally {
			keeping.delete(canvas);
		}
	}

	function run(command: Builtin, value?: string | number) {
		if (command === 'rewind') { rewindTarget = typeof value === 'number' ? value : undefined; rewinding = true; return; }
		rewinding = false;
		if (resumable && !options && command === 'model' && value === 'default') return;
		device.send({ type: 'chat.run', chatId: chat.id, command, value });
	}

	function dragover(event: DragEvent) {
		if (event.dataTransfer?.types.includes('Files')) event.preventDefault();
	}

	function drop(event: DragEvent) {
		const files = [...(event.dataTransfer?.files ?? [])];
		if (!files.length) return;
		event.preventDefault();
		void composer?.attach(files);
	}

	function links(panel: HTMLElement) {
		let timer: ReturnType<typeof setTimeout> | undefined;
		const linked = (event: Event) => {
			const anchor = (event.target as Element).closest<HTMLElement>('.text a.file');
			const file = anchor && fileLink(anchor.getAttribute('href')!, hostInfo());
			if (!file) return;
			const host = hostInfo();
			const path = chat.moved && chat.cwd && !isAbsolute(file.path, host) ? join(host, chat.cwd, file.path) : file.path;
			return { anchor, path: root && projectRelative(root, path, host), cursor: file.cursor };
		};
		const hide = () => {
			clearTimeout(timer);
			preview = undefined;
		};
		const show = (event: PointerEvent | FocusEvent, delay: number) => {
			const link = linked(event);
			const path = link?.path;
			if (!path || link.anchor.contains(event.relatedTarget as Node)) return;
			clearTimeout(timer);
			timer = setTimeout(() => (preview = { path, line: link.cursor?.line, anchor: link.anchor.getBoundingClientRect() }), delay);
		};
		const leave = (event: PointerEvent | FocusEvent) => {
			const link = linked(event);
			if (link && !link.anchor.contains(event.relatedTarget as Node)) hide();
		};
		const offs = [
			on(panel, 'click', (event) => {
				const cited = onsource && sourceLink((event.target as Element).closest('.text a')?.getAttribute('href'));
				if (cited) {
					event.preventDefault();
					return onsource(cited);
				}
				const link = linked(event);
				if (!link) return;
				event.preventDefault();
				hide();
				if (link.path) onfile?.(link.path, link.cursor);
			}),
			on(panel, 'pointerover', (event) => event.pointerType === 'mouse' && show(event, 400)),
			on(panel, 'pointerout', leave),
			on(panel, 'focusin', (event) => (event.target as Element).matches(':focus-visible') && show(event, 0)),
			on(panel, 'focusout', leave),
			on(panel, 'scroll', hide, { capture: true })
		];
		return () => {
			hide();
			for (const off of offs) off();
		};
	}

	function jumpToLatest() {
		if (!scroller) return;
		const { scrollTop, scrollHeight, clientHeight } = scroller;
		const nearby = scrollHeight - scrollTop - clientHeight <= clientHeight;
		// Pin before skipped turns lay out and move the bottom.
		pinMain?.(true);
		scroller.scrollTo({ top: scrollHeight, behavior: nearby && !prefersReducedMotion.current ? 'smooth' : 'instant' });
	}

	/** The last of `nodes`, which run down the page, to start at or above `edge`, else the first. */
	function lastAbove(nodes: ArrayLike<Element>, edge: number): Element | undefined {
		let low = 0;
		let high = nodes.length - 1;
		while (low < high) {
			const middle = (low + high + 1) >> 1;
			if (nodes[middle].getBoundingClientRect().top <= edge) low = middle;
			else high = middle - 1;
		}
		return nodes[low];
	}

	function locate(scroller: HTMLElement): Spot | undefined {
		const edge = scroller.getBoundingClientRect().top;
		// Measuring blocks of every turn would force layout of the skipped ones.
		const turn = lastAbove(scroller.querySelector(':scope > .column > .turns')!.children, edge);
		const block = turn && lastAbove(turn.querySelectorAll('[data-item]'), edge);
		const item = block?.getAttribute('data-item') ?? turn?.getAttribute('data-user-message');
		return item ? { item: Number(item), offset: (block ?? turn)!.getBoundingClientRect().top - edge } : undefined;
	}

	function follow(scroller: HTMLElement, onpin?: (bottom: boolean) => void, start?: Element | null) {
		let pinned = !start && (!onpin || !saved);
		let top = 0;
		let visible = false;
		const offset = (node: Element) => node.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
		const atBottom = () => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 2;
		// What keeps its place as the column resizes: the call the view opened at, until the reader scrolls, or an expander for the frame it was pressed in.
		let held: { node: Element; lasting: true } | { node: Element; lasting: false; top: number } | undefined = start ? { node: start, lasting: true } : undefined;
		// Scroll anchoring nudges a pinned transcript off the bottom when web fonts swap in.
		const pin = (bottom: boolean) => {
			pinned = bottom;
			scroller.style.overflowAnchor = bottom ? 'none' : '';
			onpin?.(bottom);
		};
		pin(pinned);
		if (onpin) {
			pinMain = (bottom) => {
				restoring = false;
				pin(bottom);
			};
		}
		const observer = new ResizeObserver(() => {
			if (!scroller.clientHeight) { visible = false; return; }
			if (held?.node.isConnected) {
				if (held.lasting) {
					scroller.scrollTop = offset(held.node) - offset(scroller.firstElementChild!);
				} else {
					const moved = offset(held.node) - held.top;
					// Only pull a pressed expander back up: what opened above it grows down from where the reader was.
					if (moved < 0) scroller.scrollTop += moved;
					held = undefined;
					pin(atBottom());
				}
			} else if (pinned) {
				if (scroller.scrollTop + scroller.clientHeight < scroller.scrollHeight - 1) scroller.scrollTop = scroller.scrollHeight;
			} else if (!visible && !(onpin && restoring)) {
				scroller.scrollTop = top;
			}
			top = scroller.scrollTop;
			visible = true;
		});
		observer.observe(scroller);
		observer.observe(scroller.firstElementChild!);
		const off = on(scroller, 'scroll', () => {
			if (!scroller.getClientRects().length || (onpin && restoring)) return;
			const next = scroller.scrollTop;
			const bottom = atBottom();
			if (held?.lasting && next !== top) held = undefined;
			if (onpin && !bottom) spot = locate(scroller) ?? spot;
			if (next < top || bottom) pin(bottom && !held?.lasting);
			top = scroller.scrollTop;
		});
		const offPress = on(scroller, 'click', (event) => {
			const node = (event.target as Element).closest('[aria-expanded]:not([aria-haspopup]), summary');
			if (!node) return;
			const press = (held = { node, top: offset(node), lasting: false });
			requestAnimationFrame(() => requestAnimationFrame(() => held === press && (held = undefined)));
		}, { capture: true });
		return () => {
			if (onpin) {
				savedScrolls.delete(chat.id);
				if (!pinned && spot) savedScrolls.set(chat.id, spot);
				if (savedScrolls.size > 50) savedScrolls.delete(savedScrolls.keys().next().value!);
			}
			off();
			offPress();
			observer.disconnect();
		};
	}
</script>

<!-- svelte-ignore a11y_interactive_supports_focus (Dropped images have the Attach image button as their keyboard path.) -->
<div class="panel" class:phone={form() === 'phone'} class:unlinked={!onfile} class:fresh={form() === 'desktop' && !selected && empty} role="tabpanel" hidden={!active} ondragover={dragover} ondrop={drop} {@attach links}>
	{#if !selected}
		{#if source || handoffs.length || forks.length || origin || group?.linked}
			<div class="handoffs" aria-label="Related Chats">
				{#if origin?.thread && onthread}
					{@const thread = origin.thread}
					<Button title="Home · {thread.title}" onclick={() => onthread(thread.id)}><span class="origin">Linked from Home · {thread.title}</span></Button>
				{:else if origin?.starter}
					{@const parent = origin.starter}
					<Button title={origin.name} onclick={() => starter ? onchat(starter) : onsource?.(parent.source)}><span class="origin">Linked from {origin.name}</span></Button>
				{/if}
				{#if origin}<Directing name={origin.name} showName={!origin.starter} linked={origin.linked} {chat} disabled={!live} onstop={() => device.send({ type: 'chat.interrupt', chatId: chat.id })} />{/if}
				{#if group?.linked}<LinkedChats linked={group.linked} {chats} {onchat} {onsource} />{/if}
				{#if source}<Button onclick={() => onchat(source)}>Source Chat · {source.rig}</Button>{/if}
				{#each handoffs as target (target.id)}<Button onclick={() => onchat(target)}>New Chat · {target.rig}</Button>{/each}
				{#each forks as target (target.id)}<Button onclick={() => onchat(target)}>Fork · {target.rig}</Button>{/each}
			</div>
		{/if}
		<Todos todos={chat.todos} />
	{:else if current}
		<SubagentHeader subagent={current} path={opened} {trail} main={items} onopen={open} />
	{/if}
	<div class="conversation" hidden={!!selected}>
		<div class="transcript" bind:this={scroller} {@attach (node) => follow(node, (bottom) => (ended = bottom))}>
			<div class="column">
				{#if empty}<EmptyChat rig={chat.rig} agent={chat.agent} {project} {branch} note={lasting} files={!!ownProject} />
				{:else if lasting}<p class="lasting">{lasting}</p>{/if}
				{#if thread && earlier?.sessions.length}
					<EarlierSessions {device} threadId={thread.id} sessions={earlier.sessions} continuous={thread.default} next={{ agent: chat.agent, began: earlier.began }} reports={placed} active={active && !selected} />
				{/if}
				<Transcript bind:this={transcript} thread={thread?.id} {items} onrendererror={(index, message) => device.send({ type: 'chat.render.error', chatId: chat.id, index, message })} continued={chat.continuedFrom} active={active && !selected} hidden={!active || !!selected} answered={attached ? chat.answeredQuestions : []} changes={attached ? chat.settingChanges : []} reports={attached ? placed.get(session) : []} {choices} activity={chat.activity} agent={chat.agent} resets={codexResets} {onhandoff} onopen={open} onattend={attend} {ondiff} {onkeep} onrewind={capabilities.rewinds ? (index) => run('rewind', index) : undefined} {restorable} {made} {chats} {onchat} {onsource} {onartifact} onrestore={capabilities.rewinds ? undefined : (index) => run('rewind', index)} onfork={!branching || chat.locationError || chat.recovery ? undefined : live && attached && continuable && target ? (index) => continueWith('', [], index) : live && attached && capabilities.forks ? (index) => device.send({ type: 'chat.fork', chatId: chat.id, index }) : undefined} onexpand={chat.dormant ? undefined : (index) => device.send({ type: 'chat.expand', chatId: chat.id, index })} />
				<Unread unread={chat.unread ?? []} sent={summary.sent} {agent} />
				<Queued queued={chat.queued} {waiting} disabled={!live} oncancel={(index) => device.send({ type: 'chat.unqueue', chatId: chat.id, index, revision: chat.queueRevision })} />
			</div>
		</div>
		{#if form() === 'phone' || (floatingNav && active && !selected)}<MessageNav floating {items} {scroller} {reveal} />{/if}
	</div>
	{#if selected}
		{#key opened.join('/')}
			<div class="transcript" {@attach (node) => follow(node, undefined, node.querySelector('.call.opened:not(:last-child)'))}>
				<div class="column">
					{#each calls as { path, subagent } (subagent.id)}
						<div class="call" class:opened={subagent === selected}>
							{#if subagent.prompt}<Prompt prompt={subagent.prompt} />{/if}
							{#if subagent.workflow}
								<Workflow workflow={subagent} {path} main={items} onopen={open} onattend={attend} />
							{:else}
								<Transcript items={subagent.items} main={items} {active} hidden={!active} activity={subagent.activity} {path} agent={subagent.agent ?? chat.agent} resets={codexResets} {onhandoff} onopen={open} onattend={attend} {ondiff} {onkeep} />
							{/if}
							{#if subagent.report}
								<section class="report" aria-label="Report">
									<h3>Report</h3>
									<Text item={{ kind: 'text', text: subagent.report, streaming: false, phase: 'final' }} />
								</section>
							{/if}
						</div>
					{/each}
				</div>
			</div>
		{/key}
	{/if}
	<div class="foot">
		{#if !ended && !selected}
			<div class="latest" transition:fade={{ duration: 150 }}>
				<Button round aria-label="Jump to latest" tip="Jump to latest" onclick={jumpToLatest}><ArrowDown /></Button>
			</div>
		{/if}
		{#if thread?.continuityProblem}<InlineWarning role="status">{thread.continuityProblem}</InlineWarning>{/if}
		{#if unsent}<InlineWarning role="alert">{unsent}</InlineWarning>{/if}
		{#if chat.locationError}
			<InlineWarning role="alert">{chat.locationError}</InlineWarning>
		{:else if chat.snapshotGap === prompt && !chat.dormant && !restorable.has(prompt)}
			<InlineWarning role="status">No Snapshot in this Project for this turn.</InlineWarning>
		{/if}
		{#if current}<Activity status={current.status} activity={current.activity} />{/if}
		<Tray {items} {subagents} {allCommands} todos={selected ? [] : chat.todos} compute={selected ? [] : chat.compute} changes={selected || chat.status !== 'done' || form() === 'phone' ? 0 : changes} {branch} newer={selected ? undefined : newer && `${agentNames[chat.agent]} ${newer}`} onrestart={() => device.send({ type: 'chat.restart', chatId: chat.id })} {onchanges} oncancel={(jobId) => device.send({ type: 'compute.cancel', chatId: chat.id, jobId })} onresolve={(jobId) => device.send({ type: 'compute.resolve', chatId: chat.id, jobId })} onopen={open} onattend={attend} />
		{#if !selected}
			<SideQuestions
				{...attachment.side}
				chatId={chat.id}
				disabled={!live || !!chat.locationError}
				forkable={!!handoff?.enabled()}
				oncancel={() => device.send({ type: 'chat.sideQuestion.cancel', chatId: chat.id })}
				ondismiss={(focus) => {
					device.send({ type: 'chat.sideQuestion.dismiss', chatId: chat.id });
					if (focus) composer?.focus();
				}}
				onask={(question) => composer?.retry(question)}
				oninsert={(excerpt) => composer?.insert(excerpt)}
				onfork={(excerpt) => (handoff?.enabled('fork') ? handoff.show({ mode: 'fork', draft: excerpt }) : handoff?.show({ mode: 'handoff', focus: excerpt }))}
			/>
		{/if}
		{#if request}
			{#key request.id}
				<RequestCard bind:this={card} {request} {agent} {asker} disabled={!live} onanswer={(chosen) => answer(request, chosen)} onattach={(files) => composer?.attach(files)} />
			{/key}
		{/if}
		{#if !selected}
			{#if continuable || chat.ended}
				<div class="ended">
					<p role="status">{chat.ended ? causes[chat.ended] : "This Session's worktree no longer exists"}</p>
					{#if onnewsession}
						<Button size="sm" disabled={!live} onclick={onnewsession}>New Session…</Button>
					{:else if chat.ended && chat.agentSession && chat.sessionStore !== undefined}
						{@const key = { agent: chat.agent, store: chat.sessionStore, sessionId: chat.agentSession }}
						<Button size="sm" onclick={() => device.send({ type: 'sessions.dismiss', key })}>Dismiss</Button>
					{/if}
				</div>
			{:else if switching && !copied.length}
				<div class="ended">
					<p role="status">General is switching from {chat.rig} to {defaultRig}.</p>
					{#if onnewsession}<Button size="sm" disabled={!live} onclick={onnewsession}>New Session…</Button>{/if}
				</div>
			{:else if copied.length}
				<div class="ended">
					<InlineWarning>This Session read {copied.map(({ path }) => basename(path, hostInfo())).join(', ')} before you excluded {copied.length > 1 ? 'them' : 'it'}, and may repeat it.</InlineWarning>
					{#if onnewsession}<Button size="sm" disabled={!live} onclick={onnewsession}>New Session…</Button>{/if}
				</div>
			{/if}
			{#if chat.recovery}
				{#if chat.recovery.length}
					<Button disabled={!live || !attached} onclick={() => { token = ''; choosing = true; }}>Choose checkout…</Button>
				{:else}
					<InlineWarning>No checkout of this repository could be verified.</InlineWarning>
				{/if}
			{:else if !continuable || !onnewsession}
				<ChatComposer bind:this={composer} general={thread?.default} {device} {chat} {history} {shelling} {shell} live={live && (!switching || chat.status !== 'done' || !!request)} {request} {capabilities} sidePending={attachment.side.thread.some(({ state }) => state === 'asking')} {settings} ready={resumable ? !!options : capabilities.ready} {choices} {branches} {focused} rigPicker={picker} onreach={reach} onrun={run} oncontinue={continuable && target ? continueWith : undefined} />
			{/if}
		{:else}
			<div class="subagent"><span>Subagent</span><Button onclick={() => onopen([])}>Back to Main</Button></div>
		{/if}
	</div>
</div>
{#if preview && active}<FilePreview projectId={owner} {...preview} />{/if}
<Handoff bind:this={handoff} {device} {chat} {capabilities} available={branching && !chat.locationError && attached && prompt >= 0} />
{#if movable}<MoveToWorktree bind:this={mover} {device} {chat} />{/if}
{#if chat.recovery && active}
	<Dialog bind:open={choosing} title="Choose checkout" closeButton={false}>
		<Select aria-label="Checkout" bind:value={token}>
			<option disabled value="">Select a checkout…</option>
			{#each chat.recovery as option (option.token)}
				<option value={option.token}>{option.path.split(/[\\/]/).slice(-2).join('/')}</option>
			{/each}
		</Select>
		{#if checkout}
			<p class="destination">{checkout.path}</p>
			{#if checkout.fork}
				<p>{chat.ended ? 'This Session has ended.' : `${agent} can’t resume this Session here.`} A Fork starts a new Chat with the earlier messages. The original stays unchanged.</p>
			{/if}
		{/if}
		{#snippet actions()}
			<Button onclick={() => (choosing = false)}>Cancel</Button>
			<Button variant="primary" disabled={!checkout || !live} onclick={recover}>{checkout?.fork ? 'Fork with context' : 'Use checkout'}</Button>
		{/snippet}
	</Dialog>
{/if}
<Dialog bind:open={forkFailed} title={failedTitle}>
	<p class="failure" role="alert">{forkError}</p>
	{#snippet actions()}<Button onclick={() => (forkFailed = false)}>Close</Button>{/snippet}
</Dialog>
<Rewind bind:open={rewinding} bind:target={rewindTarget} {chat} {items} canRewind={capabilities.rewinds} {restorable} unavailable={rewindUnavailable} onrewind={(index) => device.send({ type: 'chat.run', chatId: chat.id, command: 'rewind', value: index })} />

<style>
	.handoffs { display: flex; flex: none; flex-wrap: wrap; align-items: center; gap: var(--space-2); padding: var(--space-2) var(--space-4); border-bottom: var(--border-width) solid var(--border); font-size: var(--font-size-sm); }
	.handoffs :global(button) { max-width: 100%; }
	.origin { overflow: hidden; text-overflow: ellipsis; }
	.subagent { display: flex; align-items: center; justify-content: space-between; gap: var(--space-3); padding: var(--space-3) var(--space-4); font-size: var(--font-size-sm); }
	.subagent span, .failure { color: var(--muted-fg); }
	.destination { overflow-wrap: anywhere; color: var(--muted-fg); font-size: var(--font-size-sm); }
	.ended { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--space-2) var(--space-3); padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4); border: var(--border-width) solid var(--border); border-radius: var(--radius-lg); color: var(--muted-fg); font-size: var(--font-size-sm); }
	.ended p { margin: 0; overflow-wrap: anywhere; }
	.lasting { margin: 0; color: var(--muted-fg); font-family: var(--font-ui); font-size: var(--font-size-sm); text-align: center; text-wrap: balance; }
	.failure { margin: 0; overflow-wrap: anywhere; }
	.report { display: flex; flex-direction: column; gap: var(--space-1); padding: var(--space-3) var(--space-4); border: var(--border-width) solid var(--border); border-radius: var(--radius-lg); }
	.report h3 { margin: 0; font-size: inherit; font-weight: 600; }
	.conversation { position: relative; display: flex; flex: 1; min-height: 0; overflow: hidden; contain: layout style paint; }
	.conversation::before, .conversation::after { content: ''; position: absolute; z-index: 1; right: 0; left: 0; height: calc(4 * var(--space-2)); pointer-events: none; }
	.conversation::before { top: 0; height: calc(1.55 * var(--font-size-chat)); background: linear-gradient(var(--color-bg), transparent); }
	.phone .conversation::before { height: calc(4 * var(--space-2)); }
	.conversation::after { bottom: 0; background: linear-gradient(transparent, var(--color-bg)); }
	.conversation[hidden] { display: none; }
	.transcript :global(::highlight(landing)) { background-color: var(--match-bg); }
	.latest { position: absolute; z-index: 2; right: 0; bottom: calc(100% + var(--space-2)); border-radius: var(--radius-pill); box-shadow: var(--shadow-float); }
	.panel {
		--chat-gutter: calc(var(--space-6) + var(--space-3));
		position: relative;
		display: flex;
		flex-direction: column;
		height: 100%;
	}

	.panel[hidden] {
		display: none;
	}

	.unlinked :global(.text a.file) {
		color: inherit;
		text-decoration: none;
		pointer-events: none;
	}

	/* A Chat with nothing in it yet gathers its welcome and Composer at the middle. */
	.fresh {
		justify-content: center;
		padding-bottom: calc(4 * var(--space-6) + 12vh);
	}

	.fresh .conversation {
		flex: none;
	}

	.transcript {
		flex: 1;
		min-width: 0;
		min-height: 0;
		overflow-y: auto;
		padding: var(--space-8) var(--chat-gutter) calc(2 * var(--space-6));
	}

	.column {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		max-width: var(--measure);
		min-height: 100%;
		margin: 0 auto;
		line-height: 1.65;
	}

	.call {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-width: 0;
	}

	.call + .call {
		margin-top: var(--space-6);
	}

	.foot {
		position: relative;
		z-index: 1;
		display: flex;
		flex: 0 1 auto;
		flex-direction: column;
		gap: var(--space-2);
		min-height: 0;
		width: min(var(--measure), 100% - 2 * var(--chat-gutter));
		margin: 0 auto var(--space-4);
	}

	.phone .transcript {
		padding: var(--space-6) var(--space-4) calc(2 * var(--space-6));
	}

	.phone .foot {
		width: auto;
		margin: 0 var(--space-3) var(--space-3);
	}

	.phone .column {
		font-size: var(--font-size-chat);
		line-height: 1.5;
	}
</style>
