import { json, RequestError } from '#lib/files.svelte.ts';

export type Interpreter = 'sh' | 'bash' | 'python' | 'node' | 'powershell';
/** A server without an `interpreter` is one whose text is its address. */
type Material = { kind: 'skill' } | { kind: 'script'; interpreter: Interpreter } | { kind: 'server'; interpreter?: Interpreter; credentials: string[] };
export type Address = { transport: 'stdio'; program: string; arguments: string[]; files: Record<string, string> } | { transport: 'http'; url: string };
/** `blocked` waits for something only the user can supply, and `pending` for an earlier step. */
type Step = { state: 'passed' | 'failed' | 'blocked' | 'pending'; detail?: string };
export type ServerTool = { name: string; description: string; readOnly: boolean; digest: string; enabled: boolean; offered: boolean; changed: boolean };
/** How far the Host got with the MCP server in use, and what it offers. */
export type Server = { checking: boolean; report?: Record<'installation' | 'connection' | 'authentication' | 'discovery', Step>; checkedAt?: number; tools: ServerTool[] };
export type RigUse = { name: string; supported: boolean; usedAt?: number };
/** One exact text proposed for Home. The Host vouches for everything here but `claims`, which the proposing Agent wrote. */
export type Revision = Material & {
	revision: number;
	name: string;
	description: string;
	digest: string;
	claims: { source?: string; version?: string; dependencies: string[]; access: string[]; risks: string[] };
	/** The Chat it came from; `own` for one of Home's own Threads. */
	origin: { chatId: string; title: string; project?: string; own: boolean };
	createdAt: number;
	decidedAt?: number;
};
export type Integration = {
	id: string;
	status: 'proposed' | 'installed' | 'declined' | 'removed';
	revision: number;
	/** The revision in use. */
	active?: Revision;
	/** The revision waiting for the user's decision. */
	pending?: Revision;
	updatedAt: number;
};
/** A revision's text is missing once its stored file no longer matches what was submitted. */
export type Review = Integration & { activeText?: string; pendingText?: string; diff?: string; activeProgram?: string; pendingProgram?: string; server?: Server; rigs?: RigUse[] };
export type Action = { action: 'approve'; revision: number; digest: string } | { action: 'decline' | 'remove'; revision: number };

export const integrationsView = $state<{ open: boolean; id?: string }>({ open: false });

export function openIntegrations(id?: string) {
	integrationsView.id = id;
	integrationsView.open = true;
}

const post = (body: object): RequestInit => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

export async function integrations(): Promise<Integration[]> {
	return json(await fetch('/api/home/integrations'));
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

/** Runs an approved script in a Drawer Terminal, whose id it returns. */
export async function run(id: string, { revision, digest }: Revision, args: string[]): Promise<string> {
	const { terminalId } = await json<{ terminalId: string }>(await fetch(`/api/home/integrations/${id}/run`, post({ revision, digest, arguments: args })));
	return terminalId;
}
