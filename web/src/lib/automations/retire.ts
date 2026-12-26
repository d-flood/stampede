import { send } from '#lib/assistants.svelte.ts';
import type { Automation, Place, Trigger } from '#lib/automations.svelte.ts';
import { json, RequestError } from '#lib/files.svelte.ts';

/** A Thread to remove, or an Assistant to turn off. */
export type Retiring = { kind: 'thread' | 'assistant'; id: string };
/** An Automation that can't go on. */
export type Dependent = {
	id: string;
	label: string;
	trigger: Trigger;
	revision: number;
	status: Automation['status'];
	nextDue?: number;
	/** `stays` paused or proposed, `stops` before it acts, or `finishes` what it already sent. */
	effect: 'pauses' | 'stays' | 'stops' | 'finishes';
	/** Whether it could go on by delivering somewhere else. */
	redirectable: boolean;
};
export type Losses = {
	name: string;
	/** The open Chats that close. */
	chats: { title: string; working: boolean; queued: number }[];
	/** The Linked Chats, of which those `cancelled` never start. */
	linked: { id: string; title: string; path: string; cancelled: boolean; open: boolean }[];
	/** The messages that never reach a Linked Chat. */
	directions: { text: string; to: string }[];
	summaries: number;
	/** How many memories stay. */
	facts: number;
	consolidates: boolean;
	automations: Dependent[];
	/** Names all of the above, so a decision holds only for that. */
	token: string;
};

const path = ({ kind, id }: Retiring) => (kind === 'thread' ? `/api/threads/${id}/removal` : `/api/assistants/${id}/off`);

export async function losses(retiring: Retiring): Promise<Losses> {
	return json(await fetch(path(retiring)));
}

/** Removes or turns off what the user reviewed. Automations in `redirects` deliver there from now on, or to the Devices if null, and the rest pause. */
export async function retire(retiring: Retiring, token: string, redirects: Record<string, Place | null>): Promise<void> {
	const response = await fetch(path(retiring), send('POST', { token, redirects }));
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

/** Turns an Assistant on again. What paused stays paused. */
export async function turnOn(id: string): Promise<void> {
	const response = await fetch(`/api/assistants/${id}/on`, { method: 'POST' });
	if (!response.ok) throw new RequestError(response.status, await response.text());
}
