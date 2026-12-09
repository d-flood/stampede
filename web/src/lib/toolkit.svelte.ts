import type { Agent } from '#lib/config.svelte.ts';

export type ToolkitAgent = { agent: Agent; name: string; installed: boolean; signedIn: boolean | null; featured: boolean };
export type SetupStep = 'install' | 'signin';

let agents = $state.raw<ToolkitAgent[]>();

export function toolkit(): ToolkitAgent[] | undefined {
	return agents;
}

export async function loadToolkit() {
	try {
		const response = await fetch('/api/toolkit');
		if (response.ok) agents = await response.json();
	} catch {}
}

export function updateToolkit(next: ToolkitAgent[]) {
	agents = next;
}

/** Whether a Chat can start: a sign-in the Agent cannot report does not hold it back. */
export function ready({ installed, signedIn }: ToolkitAgent) {
	return installed && signedIn !== false;
}
