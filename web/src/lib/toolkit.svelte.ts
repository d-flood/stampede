import type { Agent } from '#lib/config.svelte.ts';
import type { Update } from '#lib/git.ts';
import { hostInfo } from '#lib/host-info.svelte.ts';
import { SvelteSet } from 'svelte/reactivity';

export type Phase = 'queued' | 'checking' | 'installing' | 'updating' | 'signingIn' | 'signingOut';
export type AuthMode = 'auto' | 'browser' | 'code';

export type Account = {
	identity?: string;
	detail?: string;
	method: 'oauth' | 'api-key' | 'adc' | 'gh-cli' | 'env' | 'unknown';
	canSignOut: boolean;
	sourceHint?: string;
};

export type IntegrationAccount = {
	id: string;
	label: string;
	method: string;
	active: boolean;
	identity?: string;
};

export type Integration = {
	id: string;
	name: string;
	accounts: IntegrationAccount[];
};

export type AuthPrompt =
	| { kind: 'browser'; url?: string; openedOnHost: boolean; canUseCode: boolean }
	| { kind: 'deviceCode'; url: string; code: string }
	| { kind: 'pasteCode'; url: string; prompt: string; notice?: string; submitting: boolean };

export type WorkDetails = {
	version: string | null;
	update: string | null;
	required: boolean;
	configured: boolean;
	phase: Phase | null;
	error: string | null;
	errorDetail?: string | null;
	auth?: AuthPrompt | null;
	/** The latest line of output of a running install or update. */
	progress?: string;
	startedAt?: number;
	unchecked: boolean;
};

export type ToolkitAgent = {
	agent: Agent;
	name: string;
	installed: boolean;
	signedIn: boolean | null;
	featured: boolean;
	account?: Account | null;
	integrations?: Integration[];
	work?: WorkDetails;
};

export type SetupStep = 'install' | 'signin' | 'terminal';

type Request =
	| { action: 'connect'; agent: Agent; remote?: boolean; mode?: AuthMode }
	| { action: 'signIn'; agent: Agent; remote?: boolean; mode?: AuthMode; integrationId?: string; methodId?: string }
	| { action: 'switchAccount'; agent: Agent; remote?: boolean; mode?: AuthMode; credentialId?: string }
	| { action: 'signOut'; agent: Agent; credentialId?: string }
	| { action: 'submitCode'; agent: Agent; code: string }
	| { action: 'cancel'; agent: Agent }
	| { action: 'update'; agents: Agent[]; stampede?: string }
	| { action: 'check' };

export const phaseLabels: Record<Phase, string> = {
	queued: 'Queued',
	checking: 'Checking…',
	installing: 'Installing…',
	updating: 'Updating…',
	signingIn: 'Waiting for sign-in…',
	signingOut: 'Signing out…'
};

/** Whether this Device appears to be accessing Stampede from a remote host rather than localhost. */
export function remoteBrowser() {
	if (typeof window === 'undefined') return false;
	const host = window.location.hostname;
	return host !== 'localhost' && host !== '127.0.0.1' && host !== '::1' && host !== '[::1]';
}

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

/** The Host's installed version of an Agent, when it is newer than the one `running`. */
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
		if (response.status === 409 || response.status === 400) return await response.text();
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
	agents = agents?.map((entry) =>
		entry.work && (entry.work.phase ?? 'queued') === 'queued' && chosen.includes(entry.agent)
			? { ...entry, work: { ...entry.work, phase, error, errorDetail: error ? entry.work.errorDetail : null, auth: null } }
			: entry
	);
}

/** Queues Agents behind any already being set up; false when the Host could not be asked. */
export async function setUp(request: Request & { action: 'connect' | 'update' }) {
	const chosen = request.action === 'connect' ? [request.agent] : request.agents;
	const body = request.action === 'connect' ? { ...request, remote: request.remote ?? remoteBrowser() } : request;
	if (request.action === 'connect') connecting.add(request.agent);
	mark(chosen, 'queued');
	const refusal = await send(body);
	if (refusal) mark(chosen, null, refusal);
	return !refusal;
}

export async function signIn(agent: Agent, options: { mode?: AuthMode; remote?: boolean; integrationId?: string; methodId?: string } = {}) {
	connecting.add(agent);
	mark([agent], 'queued');
	const refusal = await send({ action: 'signIn', agent, remote: options.remote ?? remoteBrowser(), mode: options.mode, integrationId: options.integrationId, methodId: options.methodId });
	if (refusal) mark([agent], null, refusal);
	return !refusal;
}

export async function switchAccount(agent: Agent, options: { mode?: AuthMode; remote?: boolean; credentialId?: string } = {}) {
	connecting.add(agent);
	mark([agent], 'queued');
	const refusal = await send({ action: 'switchAccount', agent, remote: options.remote ?? remoteBrowser(), mode: options.mode, credentialId: options.credentialId });
	if (refusal) mark([agent], null, refusal);
	return !refusal;
}

export async function signOut(agent: Agent, credentialId?: string) {
	mark([agent], 'queued');
	const refusal = await send({ action: 'signOut', agent, credentialId });
	if (refusal) mark([agent], null, refusal);
	return !refusal;
}

/** Submits a pasted authorization code to an active sign-in flow; resolves to an error string when refused. */
export async function submitAuthCode(agent: Agent, code: string) {
	return send({ action: 'submitCode', agent, code });
}

export async function cancelSetup(agent: Agent) {
	return send({ action: 'cancel', agent });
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
