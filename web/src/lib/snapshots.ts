import { invalidate, json, RequestError } from '#lib/files.svelte.ts';
import { projectUrl } from '#lib/host.ts';

export type Snapshot = {
	id: number;
	at: number;
	phase: 'before' | 'after';
	chat: string | null;
	title: string | null;
	state: 'content' | 'deleted' | 'skipped';
	reason?: 'too-large' | 'online-only';
};

export async function snapshots(projectId: string, path: string): Promise<Snapshot[]> {
	return json(await fetch(projectUrl(projectId, `snapshots?${new URLSearchParams({ path })}`)));
}

export async function restore(projectId: string, snapshot: number, path: string): Promise<void> {
	const response = await fetch(projectUrl(projectId, `snapshots/${snapshot}/restore`), {
		method: 'POST',
		headers: { 'content-type': 'application/json' },
		body: JSON.stringify({ path })
	});
	if (!response.ok) throw new RequestError(response.status, await response.text());
	invalidate(projectId);
}
