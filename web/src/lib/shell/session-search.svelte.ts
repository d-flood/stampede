import { projectHost } from '#lib/host-info.svelte.ts';
import { basename } from '#lib/paths.ts';
import { agentNames } from '#lib/config.svelte.ts';
import { ownerKey, type Chat, type Coverage, type Device, type FoundSession, type ServerMessage, type Session } from '#lib/device.svelte.ts';
import fuzzysort from 'fuzzysort';
import { onMount } from 'svelte';

/** Where a finder searches: its Device's Host, for a Project and its local worktrees. */
export type Searching = { device: Device; projectId: string; chats: Chat[]; local: Set<string> };

/** The narrowest finder, in CSS pixels, with room for a preview pane beside its results. */
export const PANE_MIN = 600;

export function sessionKey({ key }: Pick<Session, 'key'>): string {
	return [key.agent, key.store, key.sessionId].map(encodeURIComponent).join(':');
}

export function projectName(session: Session, labels?: Map<string, string>): string {
	const { project } = session;
	if (!project) return 'Drawer';
	return labels?.get(project.id) ?? (basename(project.path, projectHost(project.id)) || project.path);
}

/** Names the Agents whose Sessions the Host couldn't list or index. */
export function outOfDate({ stale }: Coverage): string | undefined {
	return stale.length ? `${new Intl.ListFormat('en').format(stale.map((agent) => agentNames[agent]))} Sessions may be out of date` : undefined;
}

/** Each Device's finders that have searched, least recent first; the Host runs only a Device's newest search. */
const senders = new Map<Device, SessionSearch[]>();

/** The Host's results for the latest query a finder typed. Call during component init. */
export class SessionSearch {
	found = $state.raw<FoundSession[]>([]);
	coverage = $state.raw<Coverage>();
	/** Whether the latest query still awaits its first reply. */
	pending = $state(false);
	#target: () => Searching | undefined;
	#onfound: (() => void) | undefined;
	#query = '';
	#current: string | undefined;
	#timer: ReturnType<typeof setTimeout> | undefined;
	#sentTo: Searching | undefined;

	/** `onfound` runs when a new query's first results arrive. */
	constructor(target: () => Searching | undefined, onfound?: () => void) {
		this.#target = target;
		this.#onfound = onfound;
		onMount(() => {
			const device = target()?.device;
			const unlisten = device?.listen({ message: (message) => this.#message(message) });
			return () => {
				clearTimeout(this.#timer);
				unlisten?.();
				this.#release();
			};
		});
	}

	get indexing(): boolean {
		return !!this.coverage && this.coverage.indexed < this.coverage.total;
	}

	set(query: string) {
		clearTimeout(this.#timer);
		this.#query = query.trim() ? query : '';
		this.#current = undefined;
		this.pending = !!this.#query;
		this.found = [];
		this.coverage = undefined;
		if (!this.#query) {
			this.#release();
			return;
		}
		this.#timer = setTimeout(() => this.#run(), 250);
	}

	#run() {
		const target = this.#target();
		if (!this.#query || !target) return;
		this.#current = crypto.randomUUID();
		this.#sentTo = target;
		senders.set(target.device, [...(senders.get(target.device) ?? []).filter((search) => search !== this), this]);
		target.device.send({ type: 'sessions.search', searchId: this.#current, projectId: target.projectId, query: this.#query });
	}

	/** Hands the Device's search back to the newest other finder still holding a query, or stops it. */
	#release() {
		if (!this.#sentTo) return;
		const { device, projectId } = this.#sentTo;
		this.#sentTo = undefined;
		const sent = senders.get(device) ?? [];
		const others = sent.filter((search) => search !== this);
		senders.set(device, others);
		if (sent.at(-1) !== this) return;
		const next = others.findLast((search) => search.#query);
		if (next) next.#run();
		else device.send({ type: 'sessions.search', searchId: crypto.randomUUID(), projectId, query: '' });
	}

	#message(message: ServerMessage) {
		if (message.type === 'hello' && this.#query) this.#run();
		if (message.type !== 'sessions.found' || message.searchId !== this.#current) return;
		this.found = message.results;
		this.coverage = message.coverage;
		if (!this.pending) return;
		this.pending = false;
		this.#onfound?.();
	}
}

/** Splits the Host's results into the focused Project's and the rest, each followed by title matches from lists already held that the Host didn't return. */
export function grouped(found: FoundSession[], held: Session[], query: string, search: Searching) {
	const live = new Map<string, Chat>();
	for (const chat of search.chats) {
		if (!chat.agentSession || !chat.sessionStore) continue;
		const key = { agent: chat.agent, store: chat.sessionStore, sessionId: chat.agentSession };
		live.set(sessionKey({ key }), chat);
	}
	const returned = new Set(found.map(sessionKey));
	const titled = fuzzysort
		.go(query, held.filter((session) => !returned.has(sessionKey(session)) && !live.has(sessionKey(session))), { key: 'title', limit: 0, threshold: 0 })
		.map(({ obj }): FoundSession => ({ ...obj, matches: 0 }));
	const hits = found.map((hit) => {
		const chat = live.get(sessionKey(hit));
		return chat && !hit.chatId ? { ...hit, chatId: chat.id } : hit;
	});
	const here = (session: Session) => session.project?.id === search.projectId || (!!session.project && search.local.has(session.project.id));
	const results = [...hits, ...titled];
	return { here: results.filter(here), other: results.filter((session) => !here(session)) };
}

function older(row: Session, end: Session) {
	if (row.updatedAt !== end.updatedAt) return row.updatedAt < end.updatedAt;
	for (const field of ['agent', 'store', 'sessionId'] as const) {
		if (row.key[field] !== end.key[field]) return row.key[field] < end.key[field];
	}
	return false;
}

export class SessionPages {
	rows = $state.raw<Session[]>([]);
	coverage = $state.raw<Coverage>();
	next = $state<string>();
	reading = $state(false);
	#pending?: string;

	watch(device: Device, projectId: string) {
		let first: string;
		let paged = false;
		const refresh = () => {
			paged = false;
			this.rows = [];
			this.coverage = undefined;
			this.next = this.#pending = undefined;
			this.reading = true;
			first = crypto.randomUUID();
			device.send({ type: 'sessions.list', projectId, requestId: first, limit: 30 });
		};
		const stop = device.listen({
			message: (message) => {
				if (message.type === 'hello') refresh();
				if (message.type !== 'sessions.listed' || message.projectId !== projectId || !message.requestId) return;
				if (message.requestId !== first && message.requestId !== this.#pending) return;
				const initial = message.requestId === first;
				const end = message.sessions.at(-1);
				const preserve = initial && paged && message.next && end;
				const rows = new Map((initial ? [] : this.rows).map((row) => [sessionKey(row), row]));
				for (const row of message.sessions) rows.set(sessionKey(row), row);
				if (preserve) {
					for (const row of this.rows) {
						const key = sessionKey(row);
						if (!rows.has(key) && older(row, end)) rows.set(key, row);
					}
				} else {
					this.next = message.next ?? undefined;
					paged = !initial;
				}
				this.rows = [...rows.values()];
				this.coverage = message.coverage;
				this.#pending = undefined;
				this.reading = false;
			}
		});
		refresh();
		return () => {
			stop();
			device.send({ type: 'sessions.list', projectId, requestId: first, limit: 0 });
		};
	}

	more({ device, projectId }: Searching) {
		if (!this.next || this.#pending) return;
		this.#pending = crypto.randomUUID();
		device.send({ type: 'sessions.list', projectId, requestId: this.#pending, limit: 30, cursor: this.next });
	}
}

export function openMatches(search: Searching, query: string, results: FoundSession[]) {
	const ids = new Set(results.map((row) => row.chatId));
	const chats = fuzzysort.go(query, search.chats, { key: (chat) => chat.title ?? chat.rig, limit: 0, threshold: 0 })
		.map(({ obj }) => obj)
		.filter((chat) => !ids.has(chat.id));
	const here = (chat: Chat) => ownerKey(chat) === search.projectId || search.local.has(ownerKey(chat));
	return { here: chats.filter(here), other: chats.filter((chat) => !here(chat)) };
}
