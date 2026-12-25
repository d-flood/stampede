import type { Automation } from '#lib/automations.svelte.ts';
import { json, RequestError } from '#lib/files.svelte.ts';
import { of } from '#lib/memory.svelte.ts';

export type Interpreter = 'sh' | 'bash' | 'python' | 'node' | 'powershell';
export const interpreters: Record<Interpreter, { name: string; extension: string }> = {
	sh: { name: 'sh', extension: 'sh' },
	bash: { name: 'Bash', extension: 'sh' },
	python: { name: 'Python', extension: 'py' },
	node: { name: 'Node.js', extension: 'js' },
	powershell: { name: 'PowerShell', extension: 'ps1' }
};
/** A server without an `interpreter` is one whose text is its address. */
type Material = { kind: 'skill' } | { kind: 'script'; interpreter: Interpreter } | { kind: 'server'; interpreter?: Interpreter; credentials: string[]; requires?: { program: string; version?: string }[] };
export type Address = { transport: 'stdio'; program: string; arguments: string[]; files: Record<string, string> } | { transport: 'http'; url: string };
/** `blocked` waits for something only the user can supply, and `pending` for an earlier step. */
type Step = { state: 'passed' | 'failed' | 'blocked' | 'pending'; detail?: string };
export type ServerTool = { name: string; description: string; readOnly: boolean; digest: string; enabled: boolean; offered: boolean; changed: boolean };
/** How a missing program would be installed. `digest` names all of it. */
export type Setup = { folder: string; digest: string } & ({ kind: 'guided'; version: string; source: string; sha256: string } | { kind: 'script'; interpreter: Interpreter; content: string } | { kind: 'command'; command: string });
/** A program a server needs. It is `unchecked` until the server is approved, as finding its version runs it. */
export type Runtime = { program: string; needs?: string; standing: 'ready' | 'missing' | 'unsuitable' | 'unchecked'; path?: string; version?: string; setup?: Setup; attempts: number; terminalId?: string };
/** A secret a server needs. Its value never comes back from the Host. */
export type Credential = { name: string; savedAt?: number };
/** How far the Host got with the MCP server in use, what it still needs, and what it offers. */
export type Server = {
	checking: boolean;
	report?: Record<'installation' | 'connection' | 'authentication' | 'discovery', Step>;
	checkedAt?: number;
	tools: ServerTool[];
	runtimes: Runtime[];
	credentials: Credential[];
	storage: { place: string; problem?: string };
};
export type RigUse = { name: string; supported: boolean; usedAt?: number };
/** One exact text proposed for an Assistant. The Host vouches for everything here but `claims`, which the proposing Agent wrote. */
export type Revision = Material & {
	revision: number;
	name: string;
	description: string;
	digest: string;
	claims: { source?: string; version?: string; dependencies: string[]; access: string[]; risks: string[] };
	/** The Chat it came from; `own` for one of its Assistant's own Threads. */
	origin: { chatId: string; title: string; project?: string; own: boolean };
	createdAt: number;
	decidedAt?: number;
};
export type Integration = {
	id: string;
	assistant: string;
	status: 'proposed' | 'installed' | 'declined' | 'removed';
	revision: number;
	/** The revision in use. */
	active?: Revision;
	/** The revision waiting for the user's decision. */
	pending?: Revision;
	/** The revision the one in use replaced, kept until that one works. */
	previous?: Revision;
	/** The removed revision whose secrets the user kept. */
	kept?: Revision;
	/** Whether the user turned it off. */
	disabled?: boolean;
	updatedAt: number;
};
/** An unfinished Automation that would call an integration. */
export type Dependent = Pick<Automation, 'id' | 'status' | 'held'> & { label: string };
/** A revision's text is missing once its stored file no longer matches what was submitted. */
export type Review = Integration & { activeText?: string; pendingText?: string; diff?: string; activeProgram?: string; pendingProgram?: string; pendingRuntimes?: Runtime[]; server?: Server; rigs?: RigUse[]; dependents?: Dependent[] };
export type Action = { action: 'approve' | 'restore'; revision: number; digest: string } | { action: 'decline' | 'disable' | 'enable' | 'forget'; revision: number } | { action: 'remove'; revision: number; keepSecrets?: boolean };

export const integrationsView = $state<{ open: boolean; id?: string; /** Home's, without one. */ assistant?: string }>({ open: false });

export function openIntegrations(assistant?: string, id?: string) {
	integrationsView.assistant = assistant;
	integrationsView.id = id;
	integrationsView.open = true;
}

const post = (body: object): RequestInit => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

export async function integrations(assistant?: string): Promise<Integration[]> {
	return json(await fetch(of('/api/home/integrations', assistant)));
}

export async function inspect(id: string): Promise<Review> {
	return json(await fetch(`/api/home/integrations/${id}`));
}

async function send(path: string, body: object): Promise<void> {
	const response = await fetch(`/api/home/integrations/${path}`, post(body));
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

export const decide = (id: string, action: Action) => send(id, action);

/** Connects to a server anew and lists its tools, without using any. */
export const check = (id: string, revision: number) => send(`${id}/check`, { revision });

/** Turns a tool on or off, as the definition on screen. */
export const choose = (id: string, revision: number, { name, digest }: ServerTool, enabled: boolean) => send(`${id}/tools`, { revision, tool: name, digest, enabled });

/** The step a server stopped at, if it did. */
export const problem = (server?: Server) => Object.values(server?.report ?? {}).find(({ detail }) => detail)?.detail;

/** Whether a server waits for a program or secret only the user can supply. */
export const lacking = (server?: Server) => !!server && (server.runtimes.some(({ standing }) => standing === 'missing' || standing === 'unsuitable') || server.credentials.some(({ savedAt }) => !savedAt));

/** Starts one setup exactly as it is on screen, and gives the Terminal it is in unless the program turned up meanwhile. */
export async function setUp(id: string, revision: number, { program, attempts }: Runtime, { digest }: Setup): Promise<string | undefined> {
	const { terminalId } = await json<{ terminalId?: string }>(await fetch(`/api/home/integrations/${id}/setup`, post({ revision, program, digest, attempts })));
	return terminalId;
}

/** Hands the Host a secret for one server, or deletes it without a `value`. */
export const enter = (id: string, revision: number, { name, savedAt }: Credential, value?: string) => send(`${id}/credentials`, { revision, name, value, savedAt });

/** Runs an approved script in a Drawer Terminal, whose id it returns. */
export async function run(id: string, { revision, digest }: Revision, args: string[]): Promise<string> {
	const { terminalId } = await json<{ terminalId: string }>(await fetch(`/api/home/integrations/${id}/run`, post({ revision, digest, arguments: args })));
	return terminalId;
}
