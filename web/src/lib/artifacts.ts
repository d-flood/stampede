import type { SessionKey } from '#lib/device.svelte.ts';
import { json, list as entries, RequestError } from '#lib/files.svelte.ts';
import { projectUrl } from '#lib/host.ts';

/** The Artifacts folder's path in the Project. */
export const FOLDER = '.stampede/artifacts';

/** A folder with an index page in the Project's Artifacts folder, which Stampede opens as a working page. */
export type Artifact = { name: string; path: string; title: string; modified: number; saved: boolean; chat?: { id: string; title: string; session?: SessionKey } };

const ARTIFACT = /^(\.stampede\/artifacts\/[^/]+)(?:\/|$)/;

export function artifactOf(path: string): string | undefined {
	const folder = path.match(ARTIFACT)?.[1];
	return folder && !/\.state$/i.test(folder) ? folder : undefined;
}

/** Whether a change at `path` can reach the Artifacts folder. */
export function touches(path: string) {
	return path === FOLDER || path.startsWith(`${FOLDER}/`) || FOLDER.startsWith(`${path}/`);
}

/** Whether the Project's Artifacts folder holds at least one artifact. */
export async function any(projectId: string): Promise<boolean> {
	try {
		return (await entries(projectId, FOLDER, true)).some((entry) => entry.hasIndex && artifactOf(entry.path));
	} catch (cause) {
		if (cause instanceof RequestError && cause.status === 404) return false;
		throw cause;
	}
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

/** Copies a Canvas from an earlier Chat into the Artifacts folder, returning the new Artifact's path. */
export async function keep(projectId: string, canvas: string): Promise<string> {
	const response = await fetch(`/api/canvases/${canvas}/keep`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ projectId }) });
	return (await json<{ path: string }>(response)).path;
}

export function download(projectId: string, name: string) {
	const link = document.createElement('a');
	link.href = projectUrl(projectId, `artifacts/download?${new URLSearchParams({ name })}`);
	link.click();
}
