import { json, RequestError } from '#lib/files.svelte.ts';

/** Times are milliseconds since the epoch. */
export type Trigger = { kind: 'once'; at: number; zone: string };
export type Step = { kind: 'notify'; message: string };
export type Outcome = 'running' | 'succeeded' | 'failed' | 'uncertain' | 'missed';
export type Occurrence = {
	id: number;
	revision: number;
	cause: 'scheduled' | 'manual';
	dueAt?: number;
	startedAt: number;
	finishedAt?: number;
	outcome: Outcome;
	unseen: boolean;
	steps: { step: Step; attempt: number; outcome: Outcome; error?: string }[];
	/** One for each browser it was pushed to. */
	deliveries: { outcome: Outcome; error?: string }[];
};
export type Automation = {
	id: string;
	revision: number;
	status: 'proposed' | 'scheduled' | 'paused' | 'finished' | 'cancelled';
	project: { id: string; path: string };
	origin: { chatId: string; title: string };
	trigger: Trigger;
	steps: Step[];
	delivery: 'devices';
	expiresAt: number;
	nextDue?: number;
	approvedAt?: number;
	updatedAt: number;
	occurrences: number;
	latest?: Occurrence;
};
export type Listed = { paused: boolean; automations: Automation[] };
type Page<T> = { items: T[]; next?: string };
export type Action = { action: 'approve' | 'pause' | 'resume' | 'cancel' | 'run'; revision: number } | { action: 'edit'; revision: number; message: string; at?: string } | { action: 'seen' };

let listed = $state.raw<Listed>({ paused: false, automations: [] });

export const automationsView = $state<{ open: boolean; id?: string }>({ open: false });

export function automations(): Listed {
	return listed;
}

export function updateAutomations(next: Listed) {
	listed = next;
}

export function openAutomations(id?: string) {
	automationsView.id = id;
	automationsView.open = true;
}

export function running(automation: Automation): boolean {
	return automation.latest?.outcome === 'running';
}

export function messageOf({ steps }: Pick<Automation, 'steps'>): string {
	return steps[0].message;
}

async function send(path: string, method: string, body: unknown) {
	const response = await fetch(`/api/automations/${path}`, { method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

export async function act(id: string, action: Action): Promise<void> {
	await send(id, 'POST', action);
}

export async function pauseAll(paused: boolean): Promise<void> {
	await send('paused', 'PUT', paused);
}

export async function inspect(id: string): Promise<Automation> {
	return json(await fetch(`/api/automations/${id}`));
}

const before = (cursor?: string) => (cursor ? `?${new URLSearchParams({ before: cursor })}` : '');

export async function history(id: string, cursor?: string): Promise<Page<Occurrence>> {
	return json(await fetch(`/api/automations/${id}/history${before(cursor)}`));
}

export async function earlier(cursor?: string): Promise<Page<Automation>> {
	return json(await fetch(`/api/automations${before(cursor)}`));
}

export function when(at: number, zone: string): string {
	return new Intl.DateTimeFormat(undefined, { weekday: 'short', month: 'short', day: 'numeric', year: 'numeric', hour: 'numeric', minute: '2-digit', timeZone: zone, timeZoneName: 'short' }).format(at);
}

/** The wall-clock time in `zone`, as a `datetime-local` field holds it. */
export function wall(at: number, zone: string): string {
	return new Intl.DateTimeFormat('sv-SE', { dateStyle: 'short', timeStyle: 'short', timeZone: zone }).format(at).replace(' ', 'T');
}
