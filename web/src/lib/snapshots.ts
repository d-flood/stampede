import { invalidate, json, RequestError } from '#lib/files.svelte.ts';
import { projectUrl } from '#lib/host.ts';

export const reasons = {
	'too-large': 'Larger than 50 MiB',
	'online-only': 'Online-only',
	budget: 'Snapshot size limit',
	'file-count': 'Snapshot file limit',
	unreadable: 'Could not read file',
	'before-turn': 'Skipped before the turn'
};

export type Reason = keyof typeof reasons;

export type Protection = {
	at: number | null;
	error: string | null;
	copied: number;
	git: number;
	skipped: number;
	files: { path: string; reason: Reason }[];
};

export async function protection(projectId: string, details: boolean): Promise<Protection> {
	return json(await fetch(projectUrl(projectId, `snapshots/status?details=${details}`)));
}

export type Snapshot = {
	id: number;
	at: number;
	phase: 'before' | 'after';
	chat: string | null;
	title: string | null;
	state: 'content' | 'deleted' | 'skipped';
	reason?: Reason;
};

/** What restoring the whole Project to a Snapshot changes. */
export type Plan = { revision: string; restore: string[]; delete: string[]; keep: { path: string; reason: Reason }[] };

export async function snapshots(projectId: string, path: string): Promise<Snapshot[]> {
	return json(await fetch(projectUrl(projectId, `snapshots?${new URLSearchParams({ path })}`)));
}

/** An artifact a turn created or changed. */
export type Made = { name: string; path: string; title: string };

/** The "before" Snapshot of each of a Chat's turns and the artifacts each made, by the index of the item that began it. */
export async function turns(projectId: string, chat: string): Promise<{ restorable: Map<number, number>; made: Map<number, Made[]> }> {
	const found: { snapshot: number; turn: number; made: Made[] }[] = await json(await fetch(projectUrl(projectId, `snapshots/turns?${new URLSearchParams({ chat })}`)));
	return { restorable: new Map(found.map(({ turn, snapshot }) => [turn, snapshot])), made: new Map(found.filter(({ made }) => made.length).map(({ turn, made }) => [turn, made])) };
}

export async function plan(projectId: string, snapshot: number): Promise<Plan> {
	return json(await fetch(projectUrl(projectId, `snapshots/${snapshot}/restore`)));
}

/** Restores `path`, or every file when it is absent, as it was in `snapshot`. */
export async function restore(projectId: string, snapshot: number, target: string | { revision: string; rewind?: { chat: string; index: number } }): Promise<void> {
	const response = await fetch(projectUrl(projectId, `snapshots/${snapshot}/restore`), {
		method: 'POST',
		headers: { 'content-type': 'application/json' },
		body: JSON.stringify(typeof target === 'string' ? { path: target } : target)
	});
	if (!response.ok) throw new RequestError(response.status, await response.text());
	invalidate(projectId);
}
