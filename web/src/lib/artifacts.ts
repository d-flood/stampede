import type { SessionKey } from '#lib/device.svelte.ts';
import { json, RequestError } from '#lib/files.svelte.ts';
import { projectUrl } from '#lib/host.ts';

/** A folder with an index page in the Project's Artifacts folder, which Stampede opens as a working page. */
export type Artifact = { name: string; path: string; title: string; modified: number; saved: boolean; chat?: { id: string; title: string; session?: SessionKey } };

const ARTIFACT = /^(artifacts\/[^/]+)(?:\/|$)/i;

export function artifactOf(path: string): string | undefined {
	const folder = path.match(ARTIFACT)?.[1];
	return folder && !/\.state$/i.test(folder) ? folder : undefined;
}

function send(projectId: string, path: string, method: string, body?: object) {
	return fetch(projectUrl(projectId, path), {
		method,
		headers: body ? { 'content-type': 'application/json' } : undefined,
		body: body && JSON.stringify(body)
	});
}

async function done(response: Response) {
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

export async function list(projectId: string): Promise<Artifact[]> {
	return json(await fetch(projectUrl(projectId, 'artifacts')));
}

export async function reorder(projectId: string, order: string[]) {
	await done(await send(projectId, 'artifacts/order', 'PUT', { order }));
}

export async function rename(projectId: string, name: string, to: string): Promise<string> {
	return (await json<{ path: string }>(await send(projectId, 'artifacts/rename', 'POST', { name, to }))).path;
}

export async function remove(projectId: string, name: string) {
	await done(await send(projectId, `artifacts?${new URLSearchParams({ name })}`, 'DELETE'));
}

export async function clearSaved(projectId: string, name: string) {
	await done(await send(projectId, `artifacts/saved?${new URLSearchParams({ name })}`, 'DELETE'));
}

export async function adopt(projectId: string, path: string): Promise<string> {
	return (await json<{ path: string }>(await send(projectId, 'artifacts/adopt', 'POST', { path }))).path;
}

export function download(projectId: string, name: string) {
	const link = document.createElement('a');
	link.href = projectUrl(projectId, `artifacts/download?${new URLSearchParams({ name })}`);
	link.click();
}
