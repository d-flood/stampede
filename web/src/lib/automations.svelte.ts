import { assistantOfThread, nameOf } from '#lib/assistants.svelte.ts';
import type { SessionKey } from '#lib/device.svelte.ts';
import { json, RequestError } from '#lib/files.svelte.ts';

/** Times are milliseconds since the epoch. */
/** A program or file by all that identifies it. */
export type Pinned = { path: string; digest: string };
export type Day = 'mon' | 'tue' | 'wed' | 'thu' | 'fri' | 'sat' | 'sun';
/** `every` counts minutes from `from`, `time` is HH:MM in `zone`, and an event is watched for wherever its owner may look unless it names where. */
export type Trigger = { zone: string } & (
	| { kind: 'once'; at: number }
	| { kind: 'interval'; from: number; every: number }
	| { kind: 'weekly'; time: string; days: Day[] }
	| { kind: 'event'; on: 'chat_waiting' | 'turn_finished' | 'run_finished' | 'ticket_merged'; project?: { id: string; path: string }; chat?: Target; epic?: { slug: string; title: string }; ticket?: number }
);
/** A schedule to ask for, without what stays the same. `at` is wall-clock time in the Automation's zone. */
export type Schedule = { at?: string; repeat?: { every_minutes: number } | { time: string; days: Day[] } };
/** One call of one tool, bound to all that identifies what would answer it. */
export type Call = {
	kind: 'call';
	/** What it does for the steps after it: `read` for logic to decide on, the others in a warning, each of whose calls waits for proof of the last. */
	role?: 'read' | 'find' | 'warn' | 'sign_out';
	integration: string;
	/** What the server was called. */
	name: string;
	revision: number;
	digest: string;
	tool: string;
	/** What runs a local server. */
	program?: Pinned;
	/** Where a remote one is. */
	url?: string;
	arguments: Record<string, unknown>;
	/** Which argument names what it acts on. */
	target?: string;
	project?: { id: string; path: string };
};
/** Python that Stampede evaluates within fixed limits. The calls of its inputs follow it, then those of its actions. */
export type Logic = { kind: 'logic'; name: string; code: string; inputs: string[]; actions: string[] };
/** A program of the Host's that runs outside the limits of Logic. */
export type HostProgram = Pinned & { kind: 'program'; arguments: string[]; /** Those its arguments name. */ files: Pinned[]; /** Other programs it needs, by name. */ requires: Record<string, Pinned>; project?: { id: string; path: string } };
/** A report a new Chat writes on what changed, reading only what its Assistant may, or only `project`. */
export type Analysis = { kind: 'analysis'; thread?: string; name: string; instructions: string; /** Absent for the one its Assistant starts Threads on. */ rig?: string; project?: { id: string; path: string } };
/** A message an Agent answers. */
export type Prompt = { kind: 'prompt'; to: Target; text: string; /** Whether it may start that Agent when it isn't running. */ reopen?: boolean };
export type Step = { kind: 'notify'; message: string } | Call | Logic | HostProgram | Analysis | Prompt;
/** `blocked` did nothing, as what the user approved no longer held. */
export type Outcome = 'running' | 'succeeded' | 'failed' | 'uncertain' | 'missed' | 'blocked' | 'redirected';
/** A conversation a report goes to. */
export type Place = { kind: 'chat' | 'thread' | 'linked'; id: string };
export type Target = Place & { title: string; session?: SessionKey; checkout?: { path: string } };
/** `quiet` keeps what a call answered in its history alone. */
export type Delivery = { kind: 'devices' } | { kind: 'quiet' } | { kind: 'report'; to: Target; push: boolean };
export type Receipt = { /** Absent for a push to a browser. */ to?: Target; attempt: number; outcome: Outcome; error?: string };
export type Occurrence = {
	id: number;
	revision: number;
	cause: 'scheduled' | 'manual' | 'event';
	dueAt?: number;
	startedAt: number;
	finishedAt?: number;
	/** When its next step is due, while it waits for that. */
	nextAt?: number;
	outcome: Outcome;
	unseen: boolean;
	steps: { step: Step; attempt: number; outcome: Outcome; error?: string; /** What the server answered, the program printed, or the logic had to tell the user. */ evidence?: string; /** When a step of a warning was proven to have happened. */ confirmedAt?: number }[];
	deliveries: Receipt[];
	/** What an analysis covered, of so many conversations. */
	window?: { from: number; until: number; count: number; gaps?: string[] };
	/** What started it, or what Stampede lost track of if `gap`. */
	event?: string;
	gap?: boolean;
	/** How many other times or events started nothing of their own. */
	skipped?: number;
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
	/** Absent for one of an Assistant's. */
	project?: { id: string; path: string };
	assistant?: string;
	origin: { chatId: string; title: string };
	trigger: Trigger;
	steps: Step[];
	/** What its logic kept for next time. */
	state?: unknown;
	delivery: Delivery;
	/** How far the reports of its analysis that arrived reach. */
	coveredUntil?: number;
	/** How many milliseconds late it may still start. */
	grace: number;
	/** When what it is due to do, or is doing, can no longer happen. */
	expiresAt?: number;
	nextDue?: number;
	/** The earliest it signs anyone out. */
	signOutAt?: number;
	approvedAt?: number;
	/** Why Stampede paused it or ended its approval. */
	held?: string;
	updatedAt: number;
	occurrences: number;
	latest?: Occurrence;
	/** Whether it has an Occurrence no Device has shown. */
	unseen?: boolean;
	undelivered?: Undelivered[];
};
export type Listed = { paused: boolean; automations: Automation[]; /** Rises with every report that reaches a conversation. */ reported?: number };
/** An Automation's output as its conversation shows it, after so many items of a Session or at its end. */
export type Report = { automation: string; occurrence: number; /** What an analysis is called, whose `text` is its Agent's Markdown. */ title?: string; text: string; at: number; session?: SessionKey; after?: number };
type Page<T> = { items: T[]; next?: string };
export type Action = { action: 'approve' | 'pause' | 'resume' | 'cancel' | 'revoke' | 'rebind' | 'run' | 'warn'; revision: number } | ({ action: 'edit'; revision: number; message?: string; late_minutes?: number; /** Minutes to put it off by, instead of `at`. */ later?: number; delivery?: { to?: Place; push: boolean; quiet?: boolean } } & Schedule) | { action: 'seen' } | { action: 'deliver'; occurrence: number; to?: Place } | { action: 'dismiss'; occurrence: number };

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
	const [step] = steps;
	if (step.kind === 'notify') return step.message;
	if (step.kind === 'logic' || step.kind === 'analysis') return step.name;
	if (step.kind === 'prompt') return `Send “${step.to.title}” a message`;
	if (step.kind === 'program') return `Run ${step.path.split(/[\\/]/).at(-1)}`;
	const target = step.target && step.arguments[step.target];
	if (step.role) return signsOut(steps) ? `Warn ${target}, then sign out 5 minutes later` : `Warn ${target}`;
	return target === undefined ? `Run ${step.tool} with ${step.name}` : `Run ${step.tool} on ${target}`;
}

export function signsOut(steps: Step[]): boolean {
	return steps.some((step) => step.kind === 'call' && step.role === 'sign_out');
}

export function callsOf({ steps }: Pick<Automation, 'steps'>): Call[] {
	return steps.filter((step) => step.kind === 'call');
}

export function callOf({ steps }: Pick<Automation, 'steps'>): Call | undefined {
	return steps[0].kind === 'call' ? steps[0] : undefined;
}

export const statuses = { proposed: 'Needs approval', scheduled: 'Scheduled', paused: 'Paused', finished: 'Finished', cancelled: 'Cancelled' } as const;

async function send(path: string, method: string, body: unknown) {
	const response = await fetch(`/api/automations/${path}`, { method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

export async function act(id: string, action: Action): Promise<void> {
	await send(id, 'POST', action);
}

/** The next times a schedule comes due, for a JSON `Schedule`. */
export async function preview(id: string, body: string): Promise<number[]> {
	return json(await fetch(`/api/automations/${id}/preview`, { method: 'POST', headers: { 'content-type': 'application/json' }, body }));
}

export async function destinations(id: string): Promise<Target[]> {
	return json(await fetch(`/api/automations/${id}/destinations`));
}

export async function reports(chatId: string): Promise<Report[]> {
	return json(await fetch(`/api/automations/reports/${chatId}`));
}

/** What the Assistant a Thread belongs to goes by. */
export const keeperOf = (threadId: string) => nameOf(assistantOfThread(threadId)?.id);

export function placeName({ kind, id, title }: Target): string {
	if (kind === 'linked') return `the Linked Chat “${title}”`;
	if (kind === 'chat') return `the Chat “${title}”`;
	return assistantOfThread(id) ? `${keeperOf(id)}’s Thread “${title}”` : `the Thread “${title}”`;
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
