import { nameOf } from '#lib/assistants.svelte.ts';
import { json, RequestError } from '#lib/files.svelte.ts';

export type Role = 'soul' | 'user' | 'agents';
export const roles: Record<Role, { title: string; file: string; about: string }> = {
	soul: { title: 'Personality', file: 'SOUL.md', about: 'How it sounds and behaves.' },
	user: { title: 'Your preferences', file: 'USER.md', about: 'What you like, and how you want things done.' },
	agents: { title: 'Operating instructions', file: 'AGENTS.md', about: 'How it goes about its work.' }
};
/** A change to one of an Assistant's files that it proposed. `diff` compares it with the text now approved. */
export type Proposal = {
	id: string;
	assistant: string;
	role: Role;
	status: 'open' | 'approved' | 'declined' | 'replaced';
	content: string;
	diff: string;
	reason: string;
	/** Where the user asked for it, as a source link. */
	source: string;
	label: string;
	createdAt: number;
};
export type Document = {
	role: Role;
	path: string;
	/** What the user wrote or approved, which alone reaches an Agent. */
	content: string;
	revision: number;
	/** An edit of the file outside Stampede. It lacks a `text` if it can't be read. */
	outside?: { digest: string; text?: string; diff?: string };
	proposal?: Proposal;
};
export type Fact = {
	id: string;
	revision: number;
	content: string;
	category: 'preference' | 'person' | 'project' | 'fact';
	importance: number;
	/** `stated` came up in passing, and `inferred` is the Assistant's guess until the user confirms it. */
	origin: 'explicit' | 'stated' | 'inferred';
	pinned: boolean;
	/** Its Assistant doesn't get it while a Project is excluded: the one it is about, or one read in the Session that led to it. */
	withheld: boolean;
	/** Whether every Thread gets it. */
	core: boolean;
	project?: { id: string; path: string; excluded: boolean };
	createdAt: number;
	updatedAt: number;
	/** Where the user said it, newest first. */
	sources: { id: string; label: string; at: number; /** Whether its Thread was removed, so nothing opens there. */ gone?: true }[];
	/** What it said before each correction, newest first. */
	earlier: { content: string; until: number }[];
};
/** `now` is what a Device made of the same memory since the file was written. */
export type Change = { kind: 'add'; text: string } | { kind: 'correct'; id: string; from: string; text: string; now?: string } | { kind: 'forget'; id: string; from: string; now?: string };
export type Known = {
	taught: number;
	documents: Document[];
	facts: Fact[];
	/** Characters of core memory. */
	used: number;
	limit: number;
	factLimit: number;
	path: string;
	/** An edit of MEMORY.md outside Stampede. */
	outside?: { digest: string; changes?: Change[] };
};
export type Standing = { assistant: string; status: 'active' | 'undone' | 'forgotten'; fact?: Fact };
/** How recall by meaning stands. `model` is on offer until its `key` is sent back to turn it on. */
export type Meaning = { model: { key: string; name: string; author: string; license: string; page: string; bytes: number; folder: string } } & (
	| { state: 'off' }
	| { state: 'downloading'; percent: number }
	| { state: 'indexing'; done: number; total: number }
	| { state: 'ready'; memories: number }
	/** The user wants it, but only shared words count for now. */
	| { state: 'unavailable'; reason: string }
);
/** What the user lets consolidation spend: up to `turns` in any `days`, on one Rig. */
export type Consent = { rig: string; turns: number; days: 1 | 7 | 30 };
/** A change that would replace a memory the user settled, or that changed while a pass ran. */
export type Suggestion = { memory: string; revision: number; content: string; suggested: string; pinned: boolean; source: string; label: string };
/** How an Assistant's memory consolidation stands. It has no Rig or limit before the user first gives them. */
export type Consolidation = Partial<Consent> & {
	status: 'off' | 'on' | 'paused';
	revision: number;
	used: number;
	/** When the limit allows another turn, once it is used up. */
	freeAt?: number;
	/** New messages no pass has read. */
	waiting: number;
	nextAt?: number;
	running: boolean;
	/** What keeps the next pass from starting, besides the limit. */
	blocked?: string;
	/** Whether it stopped trying after several failures. */
	held: boolean;
	last?: {
		state: 'learned' | 'failed' | 'stopped' | 'interrupted';
		at: number;
		rig: string;
		spent: boolean;
		messages: number;
		tokens?: { input: number; output: number };
		problem?: string;
		/** Without `content` once the memory changed again. */
		changes: { kind: 'learned' | 'corrected' | 'suggested'; memory: string; content?: string }[];
	};
	suggestions: Suggestion[];
};
/** An unsaved correction, and what the text it corrects said when it began. */
export type Draft = { text: string; was: string };

export const memoryView = $state<{ open: boolean; id?: string; /** Home's, without one. */ assistant?: string }>({ open: false });

let current = $state.raw<Meaning>();
export const meaning = () => current;

export function updateMeaning(next?: Meaning) {
	current = next;
}

/** An Assistant's own data at a route that otherwise gives Home's. */
export const of = (route: string, assistant?: string) => (assistant ? `${route}?assistant=${assistant}` : route);

export function openMemory(assistant?: string, id?: string) {
	memoryView.assistant = assistant;
	memoryView.id = id;
	memoryView.open = true;
}

export async function known(assistant?: string): Promise<Known> {
	return json(await fetch(of('/api/home/memory', assistant)));
}

export async function consolidation(assistant?: string): Promise<Consolidation> {
	return json(await fetch(of('/api/home/memory/consolidation', assistant)));
}

export async function standing(id: string): Promise<Standing> {
	return json(await fetch(`/api/home/memory/facts/${id}`));
}

export async function proposal(id: string): Promise<Proposal> {
	return json(await fetch(`/api/home/identity/proposals/${id}`));
}

async function send(method: 'POST' | 'PUT', path: string, body: object): Promise<void> {
	const response = await fetch(`/api/home/${path}`, { method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

export type Action = { action: 'correct'; content: string } | { action: 'pin'; pinned: boolean } | { action: 'confirm' | 'undo' | 'forget' };

/** Changes a memory, unless it moved on from the `revision` on screen. */
export const change = (id: string, revision: number, action: Action) => send('POST', `memory/facts/${id}`, { ...action, revision });

/** Replaces one of an Assistant's files, along with the outside edit on screen if there is one. */
export const write = (assistant: string | undefined, { role, revision, outside }: Document, content: string) => send('PUT', of(`identity/${role}`, assistant), { content, revision, outside: outside?.digest });

/** Approves or declines a proposal, as compared with the text on screen. */
export const decide = (id: string, action: { action: 'approve'; revision: number } | { action: 'decline' }) => send('POST', `identity/proposals/${id}`, action);

/** Takes over an edit of MEMORY.md, or puts Stampede's version back. */
export const reconcile = (assistant: string | undefined, digest: string, taught: number, adopt: boolean) => send('POST', of('memory/file', assistant), { digest, taught, adopt });

/** Turns recall by meaning on with the model on screen, downloading it if need be, or off, which removes it. */
export const recallByMeaning = (model: string | null) => send('PUT', 'memory/meaning', { model });

/** Allows consolidation in place of the consent at `revision`, holds it off, or ends it along with what waits for it. */
export const consolidate = (assistant: string | undefined, choice: ({ action: 'allow'; revision: number } & Consent) | { action: 'pause' | 'resume' | 'off' }) => send('POST', of('memory/consolidation', assistant), choice);

/** Takes over a suggestion in place of the memory on screen, or drops it. */
export const settleSuggestion = ({ memory, revision, suggested }: Suggestion, accept: boolean) => send('POST', `memory/suggestions/${memory}`, { revision, suggested, accept });

export function exportMemory(assistant?: string) {
	const link = document.createElement('a');
	link.href = of('/api/home/memory/export', assistant);
	link.download = `${nameOf(assistant).toLowerCase()}-memory.md`;
	link.click();
}
