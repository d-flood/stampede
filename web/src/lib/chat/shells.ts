import type { Item, Running } from '#lib/device.svelte.ts';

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

function firstLine(text: string): string {
	const trimmed = text.trim();
	const line = trimmed.split('\n', 1)[0] ?? '';
	const chars = [...line];
	if (chars.length > 200) return `${chars.slice(0, 200).join('')}…`;
	return line.length < trimmed.length ? `${line}…` : line;
}

/** Running commands reported on the Chat that are neither in `listed` (such as inside unexpanded Subagents) nor a wait among the Subagents' `activities`. */
export function unmatchedRunning(listed: Shell[], running?: Running[], activities: (string | null | undefined)[] = []): Shell[] {
	if (!running?.length) return [];
	const remaining = running.filter((entry) => entry.kind === 'command').map((entry) => entry.label);
	if (!remaining.length) return [];
	const known = listed.filter(({ item }) => item.status === 'running').map(({ item }) => item.command);
	for (const activity of activities) if (activity && waits(activity)) known.push(activity.replace(/^Running\s+/, ''));
	for (const command of known) {
		const at = remaining.indexOf(firstLine(command));
		if (at >= 0) remaining.splice(at, 1);
	}
	const counts = new Map<string, number>();
	return remaining.map((command) => {
		const seen = counts.get(command) ?? 0;
		counts.set(command, seen + 1);
		return {
			id: `running/${command}#${seen}`,
			owner: 'Subagent',
			item: { kind: 'command', command, status: 'running', output: '' }
		};
	});
}
