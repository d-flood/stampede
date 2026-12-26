import type { Item, ServerMessage } from '#lib/device.svelte.ts';

const unloaded: Item = { kind: 'unloaded' };

/** The whole transcript as far as its latest page tells, keeping what is already `held` of the pages still to come. */
export function latestPage({ start = 0, outline = [], items }: Pick<Extract<ServerMessage, { type: 'chat.items' }>, 'start' | 'outline' | 'items'>, held: Item[] = []): Item[] {
	const earlier = Array.from({ length: start }, (_, index) => held[index] ?? unloaded);
	for (const [index, item] of outline) earlier[index] = item;
	return [...earlier, ...items];
}

export function earlierPage({ start, items }: Pick<Extract<ServerMessage, { type: 'chat.earlier' }>, 'start' | 'items'>, held: Item[]): Item[] {
	return [...held.slice(0, start), ...items, ...held.slice(start + items.length)];
}

/** The first item from which every item is loaded. */
export function loadedFrom(items: Item[]): number {
	return items.findLastIndex(({ kind }) => kind === 'unloaded') + 1;
}
