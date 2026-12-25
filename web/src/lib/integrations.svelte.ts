import { json, RequestError } from '#lib/files.svelte.ts';

export type Interpreter = 'sh' | 'bash' | 'python' | 'node' | 'powershell';
type Material = { kind: 'skill' } | { kind: 'script'; interpreter: Interpreter };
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
export type Review = Integration & { activeText?: string; pendingText?: string; diff?: string; activeProgram?: string; pendingProgram?: string };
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

export async function decide(id: string, action: Action): Promise<void> {
	const response = await fetch(`/api/home/integrations/${id}`, post(action));
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

/** Runs an approved script in a Drawer Terminal, whose id it returns. */
export async function run(id: string, { revision, digest }: Revision, args: string[]): Promise<string> {
	const { terminalId } = await json<{ terminalId: string }>(await fetch(`/api/home/integrations/${id}/run`, post({ revision, digest, arguments: args })));
	return terminalId;
}
