import type { Agent } from '#lib/config.svelte.ts';
import type { Update } from '#lib/git.ts';
import { hostInfo } from '#lib/host-info.svelte.ts';
import { SvelteSet } from 'svelte/reactivity';

type Phase = 'queued' | 'checking' | 'installing' | 'updating' | 'signingIn';
type WorkDetails = {
	version: string | null;
	update: string | null;
	required: boolean;
	configured: boolean;
	phase: Phase | null;
	error: string | null;
	unchecked: boolean;
};
export type ToolkitAgent = { agent: Agent; name: string; installed: boolean; signedIn: boolean | null; featured: boolean; work?: WorkDetails };
export type SetupStep = 'install' | 'signin';
type Request = { action: 'connect'; agent: Agent } | { action: 'update'; agents: Agent[]; stampede?: string } | { action: 'check' };

export const phaseLabels: Record<Phase, string> = {
	queued: 'Queued',
	checking: 'Checking…',
	installing: 'Installing…',
	updating: 'Updating…',
	signingIn: 'Waiting for sign-in…'
};

/** Whether the Host is working, rather than waiting on its queue, a Chat or someone. */
export function underway(state?: string | null) {
	return !!state && !['queued', 'waiting', 'signingIn'].includes(state);
}

let agents = $state.raw<ToolkitAgent[]>();
let checking = $state(false);
let failure = $state('');
let replacing = $state(false);
let generation = 0;
const unreachable = 'Couldn’t reach Agent setup. Check your connection and try again.';
const connecting = new SvelteSet<Agent>();

export function toolkit() {
	return agents;
}

/** The Home Host's installed version of an Agent, when it is newer than the one `running`. */
export function newerVersion(agent: Agent, running?: string) {
	const installed = agents?.find((entry) => entry.agent === agent)?.work?.version;
	return running && installed && installed.localeCompare(running, undefined, { numeric: true }) > 0 ? installed : undefined;
}

export function setupBusy() {
	return checking || !!agents?.some((entry) => entry.work?.phase);
}

export function setupError() {
	return failure;
}

/** Whether Stampede is being replaced, whose restart would cut short any Agent setup started now. */
export function stampedeReplacing() {
	return replacing;
}

export function trackUpdate(update?: Update) {
	replacing = update?.kind === 'release' && ['starting', 'downloading', 'verifying', 'swapping', 'restarting'].includes(update.state);
}

/** Resolves to why the Host did not take the request, when it did not. */
async function send(request?: Request) {
	const current = ++generation;
	failure = '';
	try {
		const response = await fetch('/api/toolkit', request && {
			method: 'POST',
			headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify(request)
		});
		if (response.status === 409) return await response.text();
		if (!response.ok) throw new Error(await response.text());
		const entries: ToolkitAgent[] = await response.json();
		if (current === generation) agents = entries;
	} catch {
		if (request ? request.action === 'check' : current === generation) failure = unreachable;
		return unreachable;
	}
}

export async function loadToolkit() {
	if (!checking) await send();
}

export async function checkToolkit() {
	checking = true;
	await send({ action: 'check' });
	checking = false;
}

function mark(chosen: Agent[], phase: Phase | null, error: string | null = null) {
	agents = agents?.map((entry) => entry.work && (entry.work.phase ?? 'queued') === 'queued' && chosen.includes(entry.agent) ? { ...entry, work: { ...entry.work, phase, error } } : entry);
}

/** Queues Agents behind any already being set up; false when the Host could not be asked. */
export async function setUp(request: Request & { action: 'connect' | 'update' }) {
	const chosen = request.action === 'connect' ? [request.agent] : request.agents;
	if (request.action === 'connect') connecting.add(request.agent);
	mark(chosen, 'queued');
	const refusal = await send(request);
	if (refusal) mark(chosen, null, refusal);
	return !refusal;
}

function connected({ installed, signedIn, work }: ToolkitAgent) {
	return installed && signedIn === true && !!work?.configured && !work.required;
}

/** Whether an Agent being connected from this page still has progress, instructions or a failure to show. */
export function settingUp() {
	return !!agents?.some((entry) => connecting.has(entry.agent) && !connected(entry) && (entry.work?.phase || entry.work?.error));
}

export function updateToolkit(next: ToolkitAgent[]) {
	generation++;
	agents = next;
	failure = '';
}

export function ready(entry: ToolkitAgent) {
	if (entry.work && hostInfo().edition === 'work') return connected(entry) && (entry.work.phase ?? 'queued') === 'queued';
	return entry.installed && entry.signedIn !== false;
}
