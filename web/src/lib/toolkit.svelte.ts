import type { Agent } from '#lib/config.svelte.ts';
import { hostInfo } from '#lib/host-info.svelte.ts';

type WorkDetails = {
	version: string | null;
	update: string | null;
	required: boolean;
	configured: boolean;
	phase: 'waiting' | 'installing' | 'updating' | 'signingIn' | null;
	error: string | null;
	unchecked: boolean;
};
export type ToolkitAgent = { agent: Agent; name: string; installed: boolean; signedIn: boolean | null; featured: boolean; work?: WorkDetails };
export type SetupStep = 'install' | 'signin';
type Request = { action: 'connect'; agent: Agent } | { action: 'update'; agents: Agent[]; stampede?: string } | { action: 'check' };

let agents = $state.raw<ToolkitAgent[]>();
let pending = $state.raw<Request>();
let failure = $state('');
let generation = 0;

export function toolkit() {
	return agents;
}

export function setupBusy() {
	return !!pending || !!agents?.some((entry) => entry.work?.phase);
}

export function setupError() {
	return failure;
}

export async function loadToolkit(request?: Request) {
	if (pending) return;
	const current = ++generation;
	pending = request;
	failure = '';
	try {
		const response = await fetch('/api/toolkit', request && {
			method: 'POST',
			headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify(request)
		});
		if (!response.ok) throw new Error(await response.text());
		const entries: ToolkitAgent[] = await response.json();
		if (current === generation) agents = entries;
		return entries;
	} catch {
		if (current === generation || request) failure = 'Couldn’t reach Agent setup. Check your connection and try again.';
	} finally {
		if (request) pending = undefined;
	}
}

export function updateToolkit(next: ToolkitAgent[]) {
	generation++;
	agents = next;
	failure = '';
}

export function ready({ installed, signedIn, work }: ToolkitAgent) {
	if (work && hostInfo().edition === 'work') return installed && signedIn === true && work.configured && !work.required && !work.phase;
	return installed && signedIn !== false;
}
