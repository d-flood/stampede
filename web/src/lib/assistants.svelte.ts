import type { Chat, SessionKey } from '#lib/device.svelte.ts';

/** What a Session was given of its Thread's earlier messages. */
export type Began = 'clean' | 'handoff';
export type Link = { key: SessionKey; began?: Began };
export type Thread = {
	id: string;
	title: string;
	default: boolean;
	/** The Chat holding its conversation, once a Device has opened it. */
	chatId?: string;
	/** Every Session it has held, oldest first. */
	sessions: Link[];
	/** How its Chat's Session begins, until that is among `sessions`. */
	began?: Began;
};
export type Assistant = { id: string; scope: string; defaultRig: string; revision: number; threads: Thread[] };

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
