import type { Chat, Session, SessionKey } from '#lib/device.svelte.ts';
import { json } from '#lib/files.svelte.ts';
import { hostInfo } from '#lib/host-info.svelte.ts';
import { assistantOf, DRAWER } from '#lib/owner.ts';
import { basename } from '#lib/paths.ts';

/** What a Session was given of its Thread's earlier messages. */
export type Began = 'clean' | 'handoff';
export type Link = { key: SessionKey; began?: Began };
/** An excluded Project whose material a Thread was given before. */
export type Copied = { id: string; path: string; /** Whether its present Session holds it, not only earlier ones. */ current: boolean };
/** The checkout or folder a Project assistant's Thread works in. It pauses while that is `lost`. */
export type Target = { project: string; path: string; lost?: 'missing' | 'replaced' };
/** A checkout a Thread could work in instead, or the `same` one again wherever it is now. */
export type Choice = { project: string; path: string; token: string; same: boolean };
/** A Project's assistant, once someone has set it up, and where its main checkout is. */
export type Located = { path: string; assistant: string | null };
export type Thread = {
	id: string;
	title: string;
	default: boolean;
	/** It neither draws on nor adds to its Assistant's memory, for good. */
	temporary?: boolean;
	/** The Chat holding its conversation, once a Device has opened it. */
	chatId?: string;
	/** Every Session it has held, oldest first. */
	sessions: Link[];
	/** How its Chat's Session begins, until that is among `sessions`. */
	began?: Began;
	copied?: Copied[];
	/** Absent for Home's Threads. */
	target?: Target;
};
export type Assistant = {
	id: string;
	scope: string;
	/** Where its Project's main checkout is, unless it is Home. */
	project?: string;
	defaultRig: string;
	revision: number;
	threads: Thread[];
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
};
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

let listed = $state.raw<Assistant[]>([]);
let chosen = $state.raw<Record<string, string>>({});

export function updateAssistants(next: Assistant[]) {
	listed = next;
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

/** What an Assistant goes by: Home, or its Project's name. */
export function nameOf(id?: string): string {
	const project = listed.find((assistant) => assistant.id === id)?.project;
	return project ? basename(project, hostInfo()) : 'Home';
}

/** What the Drawer shows under a key it holds, rather than a Project. */
export function drawerPlace(key: string): string | undefined {
	if (key === DRAWER) return 'Drawer';
	const id = assistantOf(key);
	if (id === undefined) return;
	return listed.some((assistant) => assistant.id === id && assistant.project) ? `${nameOf(id)} assistant` : 'Home';
}

/** Changes whenever one of these revisions does, in any Assistant. */
export function revisions(...kinds: ('scopeRevision' | 'drafted' | 'integrated' | 'taught')[]): string {
	return listed.flatMap((assistant) => kinds.map((kind) => assistant[kind] ?? 0)).join();
}

export function assistantOfThread(threadId: string): Assistant | undefined {
	return listed.find(({ threads }) => threads.some(({ id }) => id === threadId));
}

export function threadOf(chatId: string): Thread | undefined {
	return listed.flatMap(({ threads }) => threads).find((thread) => thread.chatId === chatId);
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

const send = (method: 'PUT' | 'POST', body: object): RequestInit => ({ method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

/** Finds the assistant of an open Project. */
export async function assistantFor(projectId: string): Promise<Located> {
	return json(await fetch(`/api/projects/${projectId}/assistant`));
}

export async function targets(threadId: string): Promise<Choice[]> {
	return json(await fetch(`/api/threads/${threadId}/targets`));
}

/** Points a Thread at another checkout, unless either changed since it was listed. */
export async function retarget(threadId: string, token: string): Promise<void> {
	const response = await fetch(`/api/threads/${threadId}/targets`, send('POST', { token }));
	if (!response.ok) throw new Error(await response.text());
}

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

/** Finds the conversation behind a source link: its open Chat, or else its Session. */
export async function sourceOf(id: string): Promise<{ chatId: string } | { session: Session }> {
	return json(await fetch(`/api/home/sources/${id}`));
}
