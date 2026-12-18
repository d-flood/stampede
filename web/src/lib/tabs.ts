import type { ChatSummary } from '#lib/device.svelte.ts';

export function openedFirst(a: ChatSummary, b: ChatSummary) {
	return a.created - b.created || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}

export function tabKey(owner: string, id: string) {
	return JSON.stringify([owner, id]);
}
