import { send } from '#lib/assistants.svelte.ts';
import type { Trigger } from '#lib/automations.svelte.ts';
import { json } from '#lib/files.svelte.ts';

/** All that a Temporary Thread offers to keep. */
export type CopyTask =
	| { kind: 'reminder'; message: string; trigger: Trigger }
	| { kind: 'linked'; /** Where its Project is. */ path: string; fingerprint: string; task: { project: string; title: string; text: string; rig: string; model?: string; effort?: string } };
/** The Automation or Linked Chat that a task was kept as. */
export type Kept = { reminder: string } | { linked: string };

export async function keptAs(id: string): Promise<Kept | null> {
	return json(await fetch(`/api/copies/${id}`));
}

/** Keeps a task word for word in an ordinary Thread. Without one, a reminder goes to the Devices. */
export async function keepCopy(id: string, assistant: string, thread: string | null, task: CopyTask): Promise<Kept> {
	return json(await fetch(`/api/copies/${id}`, send('POST', { assistant, thread, task })));
}
