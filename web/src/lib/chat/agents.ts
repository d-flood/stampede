import { count } from '#lib/chat/count.ts';
import type { Item, Status, Subagent } from '#lib/device.svelte.ts';
import { createSubscriber } from 'svelte/reactivity';

export type Placed = { path: string[]; subagent: Subagent };

export function subagents(items: Item[], parent: string[] = []): Placed[] {
	return items.flatMap((item) => {
		if (item.kind !== 'subagent') return [];
		const path = [...parent, item.id];
		return [{ path, subagent: item }, ...subagents(item.items, path)];
	});
}

/** The status of the first unfinished Subagent, a parent before its children. */
export function unfinished(items: Item[]): Status | undefined {
	for (const item of items) {
		if (item.kind !== 'subagent') continue;
		const status = item.status === 'done' ? unfinished(item.items) : item.status;
		if (status) return status;
	}
}

export type WorkflowPhase = { title?: string; subagents: Subagent[]; queued: string[] };

/** A Workflow's Subagents by phase: the phases it declared, then any only a Subagent names, then Subagents with none. */
export function phases({ items, workflow }: Subagent): WorkflowPhase[] {
	const started = items.filter((item) => item.kind === 'subagent');
	const queued = workflow?.queued ?? [];
	const titles = new Set([...(workflow?.phases ?? []), ...started.map(({ name }) => name), ...queued.map(({ phase }) => phase)]);
	const group = (title?: string) => ({ title, subagents: started.filter(({ name }) => name === title), queued: queued.filter(({ phase }) => phase === title).map(({ label }) => label) });
	return [...[...titles].filter((title) => title !== undefined).map(group), ...(titles.has(undefined) ? [group()] : [])];
}

/** Where a Workflow has got to, e.g. "Verify 2/3 · 7/12 done". */
export function progress(workflow: Subagent) {
	const groups = phases(workflow);
	const reached = groups.findLast(({ subagents, queued }) => subagents.length + queued.length);
	const declared = workflow.workflow?.phases ?? [];
	const index = declared.indexOf(reached?.title ?? '') + 1;
	const started = groups.flatMap(({ subagents }) => subagents);
	const total = started.length + groups.reduce((sum, { queued }) => sum + queued.length, 0);
	return [reached?.title && (index ? `${reached.title} ${index}/${declared.length}` : reached.title), total && `${started.filter(({ status }) => status === 'done').length}/${total} done`].filter(Boolean).join(' · ');
}

export function conversationId(subagent: Subagent) {
	return subagent.conversation ?? subagent.id;
}

function key({ path, subagent }: Placed) {
	return [...path.slice(0, -1), conversationId(subagent)].join('/');
}

/** Every row of the Subagent conversation that the row at `path` belongs to, in call order. */
export function conversation(placed: Placed[], path: string[]): Placed[] {
	const row = placed.find((entry) => same(entry.path, path));
	return row ? placed.filter((entry) => key(entry) === key(row)) : [];
}

export function latest(placed: Placed[]): Placed[] {
	const last = new Map(placed.map((entry) => [key(entry), entry]));
	return placed.filter((entry) => last.get(key(entry)) === entry);
}

export function color(main: Item[], path: string[]) {
	const placed = subagents(main);
	const row = placed.find((entry) => same(entry.path, path));
	const index = row ? [...new Set(placed.map(key))].indexOf(key(row)) : 0;
	return `var(--subagent-${(index % 6) + 1})`;
}

export function same(a: string[], b: string[]) {
	return a.length === b.length && a.every((id, index) => id === b[index]);
}

const tick = createSubscriber((update) => {
	const timer = setInterval(update, 1000);
	return () => clearInterval(timer);
});

export function clock(startedAt: number) {
	tick();
	const seconds = Math.max(0, Math.floor((Date.now() - startedAt) / 1000));
	const pad = (value: number) => String(value).padStart(2, '0');
	const minutes = Math.floor(seconds / 60);
	if (minutes < 60) return `${minutes}:${pad(seconds % 60)}`;
	return `${Math.floor(minutes / 60)}:${pad(minutes % 60)}:${pad(seconds % 60)}`;
}

export function duration(milliseconds: number) {
	const seconds = Math.round(milliseconds / 1000);
	const minutes = Math.floor(seconds / 60);
	return minutes >= 60 ? `${Math.floor(minutes / 60)}h ${minutes % 60}m` : minutes ? `${minutes}m ${seconds % 60}s` : `${seconds}s`;
}

export function tools(count: number) {
	return `${count} ${count === 1 ? 'tool' : 'tools'}`;
}

export function totals({ durationMs, tools: used, tokens }: NonNullable<Subagent['totals']>) {
	return [duration(durationMs), tools(used), tokens !== undefined && `${count(tokens)} tokens`].filter(Boolean).join(' · ');
}
