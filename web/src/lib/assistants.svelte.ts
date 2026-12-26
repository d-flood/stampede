import type { Chat, Session, SessionKey } from '#lib/device.svelte.ts';
import { json } from '#lib/files.svelte.ts';
import { assistantOf, DRAWER } from '#lib/owner.ts';

/** What a Session was given of its Thread's earlier messages. */
export type Began = 'clean' | 'handoff';
export type Link = { key: SessionKey; began?: Began };
/** An excluded Project whose material a Thread was given before. */
export type Copied = { id: string; path: string; /** Whether its present Session holds it, not only earlier ones. */ current: boolean };
export type Thread = {
	id: string;
	title: string;
	default: boolean;
	rig?: string;
	continuityProblem?: string;
	/** It neither draws on nor adds to its Assistant's memory, for good. */
	temporary?: boolean;
	/** The Chat holding its conversation, once a Device has opened it. */
	chatId?: string;
	/** Every Session it has held, oldest first. */
	sessions: Link[];
	/** How its Chat's Session begins, until that is among `sessions`. */
	began?: Began;
	copied?: Copied[];
	/** The Linked Chats it started or queued, oldest first. */
	linked?: Linked[];
	/** The summaries it owes the user once some of those settle. */
	summaries?: Summary[];
};
/** One answer the user wants about several Linked Chats, asked of the Thread's Agent once all of them settle. */
export type Summary = { id: string; request: string; linked: string[]; /** Whether a restart left open if the Agent was asked. */ uncertain: boolean; problem?: string };
/** A message for a Linked Chat that hasn't certainly reached it. One that is `asking` needs the user to reopen its Chat. */
export type Directed = { id: string; /** The originating Chat, Thread or Automation. */ from: string; text: string; state: 'asking' | 'queued' | 'uncertain'; /** What holds it up besides the turn it waits for. */ problem?: string; created: number };
/** A Project Chat started by another Chat. Whether it's at work shows on the Chat itself. */
export type Linked = {
	id: string;
	title: string;
	/** Where it was started. */
	project: string;
	path: string;
	/** Where its Chat works now. */
	checkout?: string;
	rig: string;
	model?: string;
	effort?: string;
	state: 'queued' | 'starting' | 'started' | 'failed' | 'cancelled' | 'withdrawn';
	/** Why it never started, or what keeps it queued besides the limit. */
	problem?: string;
	/** Who may send its next instruction. */
	direction: 'assistant' | 'user';
	directions?: Directed[];
	/** Why its work was incomplete when its Chat last closed. */
	unfinished?: string;
	/** The Chat that last held it, which its Sessions find again once that closed or moved. */
	chatId?: string;
	/** Oldest first. */
	sessions: SessionKey[];
	/** The source its conversation opens by. */
	source?: string;
};
export type Assistant = {
	id: string;
	scope: string;
	defaultRig: string;
	revision: number;
	threads: Thread[];
	/** How many of its Linked Chats may be at work at once. */
	linkedLimit?: number;
	/** Rises when the Projects it may read change. */
	scopeRevision?: number;
	/** Rises when any of its Chat drafts change. */
	drafted?: number;
	/** Rises when any of its integrations change. */
	integrated?: number;
	/** How many integration proposals wait for the user's decision. */
	proposals?: number;
	/** Rises when its identity or memories change. */
	taught?: number;
	/** How many changes to its identity wait for the user's decision. */
	identityProposals?: number;
	/** Rises with whatever its memory consolidation does or waits for. */
	consolidated?: number;
	/** How many changes to its memories wait for the user's decision. */
	suggestions?: number;
};
/** An Assistant the user turned off, which keeps everything and does nothing. */
export type Disabled = { id: string };
/** A Project Home may read, unless it or the Project `within` which it lies is excluded. */
export type Readable = { id: string; path: string; open: boolean; excluded: boolean; within?: string };
export type ChatDraft = {
	id: string;
	project: string;
	path: string;
	title: string;
	text: string;
	status: 'open' | 'opened' | 'cancelled' | 'withdrawn';
	/** The Chat it was opened in. */
	chatId?: string;
};

export type ProjectLinks = { id: string; chatId: string; source: string; title: string; linkedLimit: number; linked: Linked[]; summaries: Summary[] };

let listed = $state.raw<Assistant[]>([]);
let projects = $state.raw<ProjectLinks[]>([]);
let disabled = $state.raw<Disabled[]>([]);
let chosen = $state.raw<Record<string, string>>({});

export function updateAssistants(next: Assistant[], off: Disabled[] = [], links: ProjectLinks[] = []) {
	listed = next;
	projects = links;
	disabled = off;
	for (const { id, threads } of next) {
		if (chosen[id]) continue;
		const last = sessionStorage.getItem(key(id)) ?? localStorage.getItem(key(id));
		const thread = threads.find((thread) => thread.id === last) ?? threads.find((thread) => thread.default);
		// Every window of a browser shares localStorage, so each keeps its own choice from here on.
		if (thread) remember(id, thread.id);
	}
}

/** The Host's Home, once someone has set it up. */
export function home(): Assistant | undefined {
	return listed.find(({ scope }) => scope === 'home');
}

export function assistants(): Assistant[] {
	return listed;
}

export function turnedOff(): Disabled[] {
	return disabled;
}

export function nonProjectLabel(key: string): string | undefined {
	if (key === DRAWER) return 'Drawer';
	return assistantOf(key) === undefined ? undefined : 'Home';
}

/** Changes whenever one of these revisions does, in any Assistant. */
export function revisions(...kinds: ('scopeRevision' | 'drafted' | 'integrated' | 'taught' | 'consolidated')[]): string {
	return listed.flatMap((assistant) => kinds.map((kind) => assistant[kind] ?? 0)).join();
}

export function assistantOfThread(threadId: string): Assistant | undefined {
	return listed.find(({ threads }) => threads.some(({ id }) => id === threadId));
}

export function threadTitle({ title, temporary }: Thread): string {
	return temporary ? `${title} · Temporary` : title;
}

export function threadOf(chatId: string): Thread | undefined {
	return listed.flatMap(({ threads }) => threads).find((thread) => thread.chatId === chatId);
}

const holds = ({ chatId, sessions }: Linked, chat: Pick<Chat, 'id' | 'agent' | 'sessionStore' | 'agentSession'>) =>
	chat.id === chatId || sessions.some((key) => key.agent === chat.agent && key.store === chat.sessionStore && key.sessionId === chat.agentSession);

/** The open Chat that holds a Linked Chat's conversation, wherever that went. */
export function linkedChat(linked: Linked, chats: Chat[]): Chat | undefined {
	return chats.find(({ id, closing }) => id === linked.chatId && !closing) ?? chats.findLast((chat) => !chat.closing && holds(linked, chat));
}

export function projectLinks(chatId: string): ProjectLinks | undefined {
	return projects.find((group) => group.chatId === chatId);
}

type Origin = { name: string; limit?: number; linked: Linked } & ({ thread: Thread; starter?: never } | { starter: ProjectLinks; thread?: never });

export function linkedById(id: string): Origin | undefined {
	return linkedWhere((linked) => linked.id === id);
}

export function originOf(chat: Chat): Origin | undefined {
	return linkedWhere((linked) => holds(linked, chat));
}

function linkedWhere(is: (linked: Linked) => boolean): Origin | undefined {
	for (const assistant of listed) {
		for (const thread of assistant.threads) {
			const linked = thread.linked?.find(is);
			if (linked) return { name: 'Home', limit: assistant.linkedLimit, thread, linked };
		}
	}
	for (const starter of projects) {
		const linked = starter.linked.find(is);
		if (linked) return { name: starter.title, limit: starter.linkedLimit, starter, linked };
	}
}

export type LinkedStatus = { label: string; tone: 'working' | 'waiting' | 'done' | 'failed' | 'idle' };

/** What a Linked Chat is doing, given its open Chat. */
export function linkedStatus({ state, problem, directions }: Linked, chat?: Chat): LinkedStatus {
	if (state === 'queued') return problem ? { label: 'On hold', tone: 'waiting' } : { label: 'Queued', tone: 'idle' };
	if (state === 'starting') return { label: 'Starting', tone: 'working' };
	if (state === 'failed') return { label: 'Didn’t start', tone: 'failed' };
	if (state === 'cancelled') return { label: 'Cancelled', tone: 'idle' };
	if (state === 'withdrawn') return { label: 'Withdrawn', tone: 'idle' };
	if (directions?.some((direction) => direction.state === 'asking')) return { label: 'Waiting for you', tone: 'waiting' };
	if (!chat) return { label: 'Closed', tone: 'idle' };
	if (chat.status === 'waiting') return { label: 'Waiting for you', tone: 'waiting' };
	if (chat.status === 'working' || chat.background) return { label: 'Working', tone: 'working' };
	if (directions?.some(({ state, problem }) => state === 'queued' && problem)) return { label: 'On hold', tone: 'waiting' };
	return { label: 'Turn ended', tone: 'done' };
}

/** The Sessions a Thread held before the one its Chat is on, and how that one began. */
export function earlierSessions({ sessions, began }: Thread, chat: Pick<Chat, 'agent' | 'sessionStore' | 'agentSession'>): { sessions: Link[]; began?: Began } {
	const current = sessions.findIndex(({ key }) => key.agent === chat.agent && key.store === chat.sessionStore && key.sessionId === chat.agentSession);
	return current < 0 ? { sessions, began } : { sessions: sessions.slice(0, current), began: sessions[current].began };
}

const key = (assistantId: string) => `stampede-thread-${assistantId}`;

function remember(assistantId: string, threadId: string) {
	chosen = { ...chosen, [assistantId]: threadId };
	sessionStorage.setItem(key(assistantId), threadId);
}

/** The Thread this Device last chose, or a new Device's from the last one in this browser, or else the default. */
export function currentThread({ id, threads }: Assistant): Thread | undefined {
	return threads.find((thread) => thread.id === chosen[id]) ?? threads.find((thread) => thread.default);
}

export function chooseThread(assistantId: string, threadId: string) {
	remember(assistantId, threadId);
	localStorage.setItem(key(assistantId), threadId);
}

export const send = (method: 'PUT' | 'POST', body: object): RequestInit => ({ method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

export async function readableProjects(): Promise<Readable[]> {
	return json(await fetch('/api/home/projects'));
}

export async function excludeProject(id: string, excluded: boolean) {
	const response = await fetch(`/api/home/projects/${id}`, send('PUT', { excluded }));
	if (!response.ok) throw new Error(await response.text());
}

export async function chatDraft(id: string): Promise<ChatDraft> {
	return json(await fetch(`/api/home/drafts/${id}`));
}

export async function settleDraft(id: string, action: { action: 'open'; rig: string; text: string } | { action: 'cancel' }): Promise<ChatDraft> {
	return json(await fetch(`/api/home/drafts/${id}`, send('POST', action)));
}

/** The opening message a Linked Chat gets. */
export async function linkedOpening(id: string): Promise<string> {
	return (await json<{ text: string }>(await fetch(`/api/home/linked/${id}`))).text;
}

async function actOnLinked(id: string, action: object): Promise<void> {
	const response = await fetch(`/api/home/linked/${id}`, send('POST', action));
	if (!response.ok) throw new Error(await response.text());
}

/** Takes a Linked Chat out of the queue. */
export const cancelLinked = (id: string) => actOnLinked(id, { action: 'cancel' });

/** Takes over a Linked Chat, or hands it back to its Assistant. */
export const directLinked = (id: string, to: Linked['direction']) => actOnLinked(id, { action: 'direct', to });

/** Reopens a Linked Chat for one message its Assistant asked to send. */
export const allowDirected = (id: string, direction: string) => actOnLinked(id, { action: 'allow', direction });

export const discardDirected = (id: string, direction: string) => actOnLinked(id, { action: 'discard', direction });

export async function cancelSummary(id: string): Promise<void> {
	const response = await fetch(`/api/home/summaries/${id}`, { method: 'DELETE' });
	if (!response.ok) throw new Error(await response.text());
}

/** Finds the conversation behind a source link: its open Chat, or else its Session. */
export async function sourceOf(id: string): Promise<{ chatId: string } | { session: Session }> {
	return json(await fetch(`/api/home/sources/${id}`));
}
