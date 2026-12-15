<script lang="ts">
	import Calls from '#lib/chat/Calls.svelte';
	import Canvas from '#lib/chat/Canvas.svelte';
	import Html from '#lib/chat/Html.svelte';
	import Made from '#lib/chat/Made.svelte';
	import Media from '#lib/chat/Media.svelte';
	import Notice from '#lib/chat/Notice.svelte';
	import Spawn from '#lib/chat/Spawn.svelte';
	import Text from '#lib/chat/Text.svelte';
	import User from '#lib/chat/User.svelte';
	import Questions from '#lib/chat/Questions.svelte';
	import Shell from '#lib/chat/Shell.svelte';
	import type { Agent } from '#lib/config.svelte.ts';
	import type { AnsweredQuestions, Choice, Item, ResetCredits, Setting, SettingChange, Subagent } from '#lib/device.svelte.ts';
	import type { Made as Artifact } from '#lib/snapshots.ts';
	import { tick } from 'svelte';

	type Entry = Item | { kind: 'questions'; record: AnsweredQuestions } | { kind: 'setting'; record: SettingChange };
	let { host, onrendererror, items, continued, main, active = true, answered = [], changes = [], choices, activity, path = [], agent, resets, outlined, restorable, made, onartifact, onopen, onattend, ondiff, onkeep, onexpand, onrewind, onrestore, onfork, onhandoff }: { host: string | undefined; onrendererror?: (index: number, message: string) => void; items: Item[]; /** The title of the Session this Chat continues. */ continued?: string; main?: Item[]; active?: boolean; answered?: AnsweredQuestions[]; changes?: SettingChange[]; choices?: Record<Setting, Choice[]>; activity?: string | null; path?: string[]; agent?: Agent; resets?: ResetCredits | null; /** The item whose block wears an outline. */ outlined?: number; /** The user messages whose turn files can be restored to before. */ restorable?: ReadonlyMap<number, number>; /** The artifacts each turn made, by the index of its user message. */ made?: ReadonlyMap<number, Artifact[]>; onartifact?(path: string): void; onhandoff?(): void; onopen(path: string[]): void; onattend(subagent: string): void; ondiff?(path: string): void; onkeep?(canvas: string): void; onexpand?(index: number): void; onrewind?(index: number): void; onrestore?(index: number): void; onfork?(index: number): void } = $props();
	const annotations = $derived.by(() => {
		const byIndex = new Map<number, Entry[]>();
		function add(entry: Exclude<Entry, Item>) {
			const after = entry.record.after;
			const group = byIndex.get(after) ?? [];
			group.push(entry);
			byIndex.set(after, group);
		}
		for (const record of answered) add({ kind: 'questions', record });
		for (const record of changes) add({ kind: 'setting', record });
		return byIndex;
	});
	const entries = $derived.by(() => {
		if (!annotations.size) return items;
		const entries: Entry[] = [];
		items.forEach((item, index) => {
			entries.push(...(annotations.get(index) ?? []), item);
		});
		for (const [after, records] of annotations) {
			if (after >= items.length) entries.push(...records);
		}
		return entries;
	});

	const names = { model: 'Model', effort: 'Effort', speed: 'Speed', ultracode: 'Ultracode', mode: 'Permission mode' };
	function label(setting: Setting, value: string | null) {
		if (!value) return setting === 'speed' ? 'Standard' : setting === 'ultracode' ? 'Off' : 'Default';
		const text = choices?.[setting].find((choice) => choice.value === value)?.label ?? value;
		if (setting === 'model') return text;
		if (text === 'xhigh') return 'Extra high';
		return text.replace(/^./, (first) => first.toUpperCase());
	}

	const positions = $derived(new Map(items.map((item, index) => [item, index])));

	const prompts = $derived.by(() => {
		const prompts = new Map<Item, { index: number; number: number }>();
		items.forEach((item, index) => item.kind === 'user' && prompts.set(item, { index, number: prompts.size + 1 }));
		return prompts;
	});

	function interim(item: Entry) {
		return !['user', 'shell', 'text', 'html', 'media', 'notice', 'questions', 'setting'].includes(item.kind) && !(item.kind === 'canvas' && item.write);
	}

	type Block = { kind: 'spawn' | 'rail' | 'plain'; indices: number[]; entries: Entry[] };
	let previous: Block[][] = [];
	// Reuse unchanged turns so a new item re-renders only the turn it lands in.
	const turns = $derived.by(() => {
		const built = entries.reduce<Block[][]>((turns, item, index) => {
			const kind = item.kind === 'subagent' ? 'spawn' : interim(item) ? 'rail' : 'plain';
			if (!turns.length || (item.kind === 'user' && turns.at(-1)!.length)) turns.push([]);
			const turn = turns.at(-1)!;
			const last = turn.at(-1);
			if (kind !== 'plain' && last?.kind === kind) {
				last.indices.push(index);
				last.entries.push(item);
			} else turn.push({ kind, indices: [index], entries: [item] });
			return turns;
		}, []);
		previous = built.map((turn, index) => (same(turn, previous[index]) ? previous[index] : turn));
		return previous;
	});

	function same(turn: Block[], before: Block[] | undefined) {
		return turn.length === before?.length && turn.every((block, index) => {
			const old = before[index];
			return block.kind === old.kind && block.indices[0] === old.indices[0] && block.entries.length === old.entries.length && block.entries.every((entry, at) => entry === old.entries[at]);
		});
	}

	// Render the newest turns first and older ones in idle time, so a long Chat paints without a long freeze.
	const batch = 10;
	let limit = $state(batch);
	const shown = $derived(turns.length > limit ? turns.slice(-limit) : turns);

	$effect(() => {
		if (!active || limit === Infinity || !turns.length) return;
		if (limit >= turns.length) {
			limit = Infinity;
			return;
		}
		if (typeof requestIdleCallback !== 'function') {
			const timer = setTimeout(() => (limit += batch));
			return () => clearTimeout(timer);
		}
		const idle = requestIdleCallback(() => (limit += batch));
		return () => cancelIdleCallback(idle);
	});

	let root = $state<HTMLElement>();

	export async function reveal(item: number, land: (node: HTMLElement) => void) {
		const target = items[item];
		const at = turns.findIndex((turn) => turn.some((block) => block.entries.includes(target)));
		if (at < 0) return;
		// A turn above keeps the target off scroll offset 0, where browsers stop anchoring as older turns render in.
		limit = Math.max(limit, turns.length - at + 1);
		await tick();
		const block = turns[at].find((block) => block.entries.includes(target))!;
		const node = root?.querySelector<HTMLElement>(`[data-item="${positions.get(block.entries[0] as Item)}"]`);
		if (node) land(node);
	}

	function role(block: Block) {
		if (block.kind === 'rail') return 'activity';
		if (block.kind === 'spawn') return 'subagent';
		const [item] = block.entries;
		return item.kind === 'user' ? 'prompt' : item.kind === 'text' ? item.phase : 'other';
	}

	const quiet = ['commentary', 'activity', 'subagent'];

	function space(turn: Block[], index: number) {
		if (!index) return undefined;
		if (turn[index].entries[0].kind === 'setting' && turn[index - 1].entries[0].kind === 'setting') return 'var(--space-1)';
		const [previous, current] = [role(turn[index - 1]), role(turn[index])];
		if (previous === 'prompt') return '20px';
		if (current === 'final') return '22px';
		if (previous === 'activity' && current === 'commentary') return '14px';
		if (quiet.includes(previous) && quiet.includes(current)) return '8px';
		return 'var(--space-4)';
	}
</script>

{#snippet entry(item: Entry)}
	{#if item.kind === 'user'}
		{@const prompt = prompts.get(item)!}
		<User {host} {item} {continued} first={prompt.number === 1} index={prompt.index} number={prompt.number} {onrewind} onrestore={restorable?.has(prompt.index) ? onrestore : undefined} {onfork} />
	{:else if item.kind === 'text'}
		<Text {item} {active} />
	{:else if item.kind === 'html'}
		{@const at = positions.get(item)}
		<Html {item} onerror={onrendererror && at !== undefined ? (message) => onrendererror?.(at, message) : undefined} />
	{:else if item.kind === 'media'}
		<Media {host} {item} />
	{:else if item.kind === 'canvas'}
		<Canvas {item} {onkeep} />
	{:else if item.kind === 'shell'}
		<Shell {item} onexpand={onexpand && (() => onexpand(items.indexOf(item)))} />
	{:else if item.kind === 'notice'}
		<Notice {item} {agent} {resets} {onhandoff} />
	{:else if item.kind === 'setting'}
		{@const { setting, from, to, pending } = item.record}
		<div class="change">
			{names[setting]}{pending ? ' next turn' : ' changed'} · {label(setting, from)} → <strong>{label(setting, to)}</strong>
		</div>
	{:else if item.kind === 'questions'}
		<Questions {host} record={item.record} />
	{/if}
{/snippet}

<div class="turns" bind:this={root}>
	{#each shown as turn (turn[0].indices[0])}
		{@const first = turn[0].entries[0]}
		<div class="turn" data-user-message={first.kind === 'user' ? prompts.get(first)!.index : undefined}>
			{#each turn as block, index (block.indices[0])}
				{@const at = positions.get(block.entries[0] as Item)}
				<div class="block" class:outlined={at !== undefined && at === outlined} data-item={at} style:margin-top={space(turn, index)}>
					{#if block.kind === 'spawn'}
						<Spawn subagents={block.entries.filter((item): item is Subagent => item.kind === 'subagent')} {path} main={main ?? items} {onopen} {onattend} />
					{:else if block.kind === 'rail'}
						<Calls items={block.entries.filter((item): item is Item => item.kind !== 'questions' && item.kind !== 'setting')} activity={block === turns.at(-1)!.at(-1) ? activity : null} open={path.length > 0} {ondiff} {onkeep} onexpand={onexpand && ((item) => onexpand(items.indexOf(item)))} />
					{:else}
						{@render entry(block.entries[0])}
					{/if}
				</div>
			{/each}
			{#if first.kind === 'user' && onartifact}
				{@const artifacts = made?.get(prompts.get(first)!.index)}
				{#if artifacts?.length}<div class="block" style:margin-top="var(--space-4)"><Made {artifacts} {onartifact} /></div>{/if}
			{/if}
		</div>
	{/each}
</div>

<style>
	.turns {
		display: flex;
		flex-direction: column;
		gap: 44px;
	}

	.turn,
	.block {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.change {
		color: var(--muted-fg);
		font-family: var(--font-ui);
		font-size: var(--font-size-sm);
		overflow-wrap: anywhere;
	}

	.change strong {
		color: var(--color-fg);
		font-weight: 500;
	}

	.outlined {
		border-radius: var(--radius-md);
		outline: calc(2 * var(--border-width)) solid var(--selected-border);
		outline-offset: var(--space-2);
	}

	/* Skipped turns resize as they scroll into view, which only scroll anchoring keeps steady. */
	@supports (overflow-anchor: auto) {
		.turn {
			content-visibility: auto;
			contain-intrinsic-size: auto 500px;
			/* Room for focus rings and a prompt's actions button, which paint containment would clip. */
			overflow-clip-margin: var(--space-6);
		}
	}

	@media (pointer: coarse) and ((max-width: 767px) or (max-height: 767px)) {
		.turns {
			gap: 32px;
		}
	}
</style>
