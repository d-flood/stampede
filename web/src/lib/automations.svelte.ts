import type { SessionKey } from '#lib/device.svelte.ts';
import { json, RequestError } from '#lib/files.svelte.ts';

/** Times are milliseconds since the epoch. */
export type Trigger = { kind: 'once'; at: number; zone: string };
export type Step = { kind: 'notify'; message: string };
export type Outcome = 'running' | 'succeeded' | 'failed' | 'uncertain' | 'missed' | 'redirected';
/** A conversation a report goes to. */
export type Place = { kind: 'chat' | 'thread'; id: string };
export type Target = Place & { title: string; session?: SessionKey };
export type Delivery = { kind: 'devices' } | { kind: 'report'; to: Target; push: boolean };
export type Receipt = { /** Absent for a push to a browser. */ to?: Target; attempt: number; outcome: Outcome; error?: string };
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
	deliveries: Receipt[];
};
/** One reason reports can't reach their conversation. */
export type Undelivered = {
	/** The first it holds up, which stands for the rest. */
	occurrence: Occurrence;
	reports: number;
	error: string;
	since: number;
	dismissed: boolean;
};
export type Automation = {
	id: string;
	revision: number;
	status: 'proposed' | 'scheduled' | 'paused' | 'finished' | 'cancelled';
	project: { id: string; path: string };
	origin: { chatId: string; title: string };
	trigger: Trigger;
	steps: Step[];
	delivery: Delivery;
	expiresAt: number;
	nextDue?: number;
	approvedAt?: number;
	updatedAt: number;
	occurrences: number;
	latest?: Occurrence;
	/** Whether it has an Occurrence no Device has shown. */
	unseen?: boolean;
	undelivered?: Undelivered[];
};
export type Listed = { paused: boolean; automations: Automation[]; /** Rises with every report that reaches a conversation. */ reported?: number };
/** An Automation's output as its conversation shows it, after so many items of a Session or at its end. */
export type Report = { automation: string; occurrence: number; text: string; at: number; session?: SessionKey; after?: number };
type Page<T> = { items: T[]; next?: string };
export type Action = { action: 'approve' | 'pause' | 'resume' | 'cancel' | 'run'; revision: number } | { action: 'edit'; revision: number; message: string; at?: string; delivery?: { to?: Place; push: boolean } } | { action: 'seen' } | { action: 'deliver'; occurrence: number; to?: Place } | { action: 'dismiss'; occurrence: number };

let listed = $state.raw<Listed>({ paused: false, automations: [] });

export const automationsView = $state<{ open: boolean; id?: string; occurrence?: number }>({ open: false });

export function automations(): Listed {
	return listed;
}

export function updateAutomations(next: Listed) {
	listed = next;
}

export function openAutomations(id?: string, occurrence?: number) {
	automationsView.id = id;
	automationsView.occurrence = occurrence;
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

export async function destinations(id: string): Promise<Target[]> {
	return json(await fetch(`/api/automations/${id}/destinations`));
}

export async function reports(chatId: string): Promise<Report[]> {
	return json(await fetch(`/api/automations/reports/${chatId}`));
}

export function placeName({ kind, title }: Target): string {
	return kind === 'thread' ? `Home’s Thread “${title}”` : `the Chat “${title}”`;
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
