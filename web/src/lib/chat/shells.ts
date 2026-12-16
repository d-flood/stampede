import type { Item } from '#lib/device.svelte.ts';

type Command = Extract<Item, { kind: 'command' }>;
export type Shell = { id: string; owner: string; item: Command };

// Requires the wait to come first, because work chained before it may still be running. Short sleeps would flicker the marks.
const VALUE = String.raw`(?:"[^"]*"|'[^']*'|\$\([^)]*\)|\$(?!\()|[^\s;&"'$])*`;
const SETUP = String.raw`(?:(?:\w+=|cd\s+)${VALUE}[ \t]*(?:;|&&|\n)\s*)*`;
const WRAPPER = String.raw`(?:timeout\s+\S+\s+)?(?:\S*sh\s+-l?c\s+["'])?`;
const WAIT = new RegExp(String.raw`^Running\s+${SETUP}${WRAPPER}(?:sleep\s+\d{2,}|(?:until|while|for)\s[\s\S]*?\bsleep\s+\S+\s*[;\n]\s*done\b)`);

export function waits(activity?: string | null): boolean {
	return !!activity && WAIT.test(activity);
}

export function isWait(command: Command, activity?: string | null): boolean {
	return command.status === 'running' && activity === `Running ${command.command}` && waits(activity);
}

export function commands(items: Item[], parent = '', owner = 'Main', activity?: string | null): Shell[] {
	return items.flatMap((item, index) => {
		const id = `${parent}/${index}`;
		if (item.kind === 'subagent') return commands(item.items, id, item.name || item.task, item.activity);
		return item.kind === 'command' && !isWait(item, activity) ? [{ id, owner, item }] : [];
	});
}
