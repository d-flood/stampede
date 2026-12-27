<script lang="ts">
	import type { Report as Delivered } from '#lib/automations.svelte.ts';
	import AutomationItem from '#lib/automations/AutomationItem.svelte';
	import Report from '#lib/automations/Report.svelte';
	import Calls from '#lib/chat/Calls.svelte';
	import Canvas from '#lib/chat/Canvas.svelte';
	import ChatDraft from '#lib/chat/ChatDraft.svelte';
	import KeepTask from '#lib/chat/KeepTask.svelte';
	import LinkedChat from '#lib/chat/LinkedChat.svelte';
	import IntegrationItem from '#lib/integrations/IntegrationItem.svelte';
	import IdentityItem from '#lib/memory/IdentityItem.svelte';
	import MemoryItem from '#lib/memory/MemoryItem.svelte';
	import { copyFromClick, setCopyDelegate } from '#lib/chat/copy-delegate.ts';
	import Html from '#lib/chat/Html.svelte';
	import Made from '#lib/chat/Made.svelte';
	import Media from '#lib/chat/Media.svelte';
	import Notice from '#lib/chat/Notice.svelte';
	import Spawn from '#lib/chat/Spawn.svelte';
	import Text from '#lib/chat/Text.svelte';
	import User from '#lib/chat/User.svelte';
	import { loadedFrom } from '#lib/chat/pages.ts';
	import Questions from '#lib/chat/Questions.svelte';
	import SentAt from '#lib/chat/SentAt.svelte';
	import Shell from '#lib/chat/Shell.svelte';
	import type { Agent } from '#lib/config.svelte.ts';
	import type { AnsweredQuestions, Chat, Choice, Item, ResetCredits, Setting, SettingChange, Subagent } from '#lib/device.svelte.ts';
	import { whenIdle } from '#lib/paint.svelte.ts';
	import type { Made as Artifact } from '#lib/snapshots.ts';
	import Loading from '#lib/ui/Loading.svelte';
	import { tick, untrack } from 'svelte';
	import { on } from 'svelte/events';
	import { SvelteSet } from 'svelte/reactivity';

	setCopyDelegate();

	type Entry = Item | { kind: 'questions'; record: AnsweredQuestions } | { kind: 'setting'; record: SettingChange } | { kind: 'report'; record: Delivered & { after: number } };
	let { thread, onrendererror, items, continued, main, active = true, hidden = false, answered = [], changes = [], reports = [], choices, activity, path = [], agent, resets, outlined, restorable, made, chats, onchat, onsource, onartifact, onopen, onattend, ondiff, onkeep, onexpand, onrewind, onrestore, onfork, onhandoff }: { /** The Thread it belongs to. */ thread?: string; onrendererror?: (index: number, message: string) => void; items: Item[]; /** The title of the Session this Chat continues. */ continued?: string; main?: Item[]; active?: boolean; hidden?: boolean; answered?: AnsweredQuestions[]; changes?: SettingChange[]; reports?: (Delivered & { after: number })[]; choices?: Record<Setting, Choice[]>; activity?: string | null; path?: string[]; agent?: Agent; resets?: ResetCredits | null; /** The item whose block wears an outline. */ outlined?: number; /** The user messages whose turn files can be restored to before. */ restorable?: ReadonlyMap<number, number>; /** The artifacts each turn made, by the index of its user message. */ made?: ReadonlyMap<number, Artifact[]>; chats?: Chat[]; onchat?(chat: Chat): void; onsource?(id: string): void; onartifact?(path: string): void; onhandoff?(): void; onopen?(path: string[]): void; onattend?(subagent: string): void; ondiff?(path: string): void; onkeep?(canvas: string): void; onexpand?(index: number): void; onrewind?(index: number): void; onrestore?(index: number): void; onfork?(index: number): void } = $props();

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
		for (const record of reports) add({ kind: 'report', record });
		return byIndex;
	});

	const names = { model: 'Model', effort: 'Effort', speed: 'Speed', ultracode: 'Ultracode', mode: 'Permission mode' };
	function label(setting: Setting, value: string | null) {
		if (!value) return setting === 'speed' ? 'Standard' : setting === 'ultracode' ? 'Off' : 'Default';
		const text = choices?.[setting].find((choice) => choice.value === value)?.label ?? value;
		if (setting === 'model') return text;
		if (text === 'xhigh') return 'Extra high';
		return text.replace(/^./, (first) => first.toUpperCase());
	}

	function interim(item: Entry) {
		return !['user', 'shell', 'text', 'html', 'media', 'automation', 'draft', 'linked', 'copy', 'integration', 'memory', 'identity', 'notice', 'questions', 'setting', 'report'].includes(item.kind) && !(item.kind === 'canvas' && item.write);
	}

	type Block = { kind: 'spawn' | 'rail' | 'plain'; indices: number[]; entries: Entry[] };
	type Layout = {
		positions: Map<Item, number>;
		prompts: Map<Item, { index: number; number: number }>;
		turns: Block[][];
	};

	function pushEntry(turns: Block[][], item: Entry, index: number) {
		const kind = item.kind === 'subagent' ? 'spawn' : interim(item) ? 'rail' : 'plain';
		if (!turns.length || (item.kind === 'user' && turns.at(-1)!.length)) turns.push([]);
		const turn = turns.at(-1)!;
		const last = turn.at(-1);
		if (kind !== 'plain' && last?.kind === kind) {
			last.indices.push(index);
			last.entries.push(item);
		} else {
			turn.push({ kind, indices: [index], entries: [item] });
		}
	}

	function same(turn: Block[], before: Block[] | undefined) {
		return turn.length === before?.length && turn.every((block, index) => {
			const old = before[index];
			return block.kind === old.kind && block.indices[0] === old.indices[0] && block.entries.length === old.entries.length && block.entries.every((entry, at) => entry === old.entries[at]);
		});
	}

	const loaded = $derived(loadedFrom(items));
	/** The keys of turns that were first shown cut off by a page, by where they turned out to start. */
	const cutKeys = new Map<number, number>();
	const startOf = (turn: Block[]) => turn[0].indices[0];
	const keyOf = (turn: Block[]) => cutKeys.get(startOf(turn)) ?? startOf(turn);

	let prevItems: Item[] = [];
	let prevAnnotated = false;
	let prevLayout: Layout = { positions: new Map(), prompts: new Map(), turns: [] };

	// Reuse unchanged turns and incrementally extend positions/prompts/turns on tail updates.
	const layout = $derived.by((): Layout => {
		const list = items;
		const hasAnnotations = annotations.size > 0;
		if (!hasAnnotations && !prevAnnotated && prevItems.length > 0 && list.length >= prevItems.length && prevLayout.turns.length > 0) {
			const minLen = prevItems.length;
			let samePrefix = 0;
			while (samePrefix < minLen && list[samePrefix] === prevItems[samePrefix]) samePrefix++;
			if (samePrefix === minLen && list.length === minLen) {
				return prevLayout;
			}
			const tailOnly = list.length === minLen && samePrefix === minLen - 1;
			const lastTurnStart = startOf(prevLayout.turns.at(-1)!);
			if (samePrefix >= lastTurnStart) {
				const positions = prevLayout.positions;
				const prompts = prevLayout.prompts;
				for (let index = samePrefix; index < prevItems.length; index++) {
					const old = prevItems[index];
					positions.delete(old);
					if (old.kind === 'user') prompts.delete(old);
				}
				for (let index = samePrefix; index < list.length; index++) {
					const item = list[index];
					positions.set(item, index);
					if (item.kind === 'user') prompts.set(item, { index, number: prompts.size + 1 });
				}
				const nextTurns = prevLayout.turns.slice(0, -1);
				for (let index = lastTurnStart; index < list.length; index++) {
					pushEntry(nextTurns, list[index], index);
				}
				if (tailOnly) prevItems[minLen - 1] = list[minLen - 1];
				else prevItems = list.slice();
				prevAnnotated = false;
				prevLayout = { positions, prompts, turns: nextTurns };
				return prevLayout;
			}
		}

		const positions = new Map<Item, number>();
		const prompts = new Map<Item, { index: number; number: number }>();
		for (let index = 0; index < list.length; index++) {
			const item = list[index];
			positions.set(item, index);
			if (item.kind === 'user') prompts.set(item, { index, number: prompts.size + 1 });
		}
		let first = loaded;
		const entries: Entry[] = hasAnnotations
			? (() => {
					const built: Entry[] = [];
					for (let index = 0; index < list.length; index++) {
						const group = annotations.get(index);
						if (group) built.push(...group);
						if (loaded && index === loaded) first = built.length;
						built.push(list[index]);
					}
					for (const [after, records] of annotations) {
						if (after >= list.length) built.push(...records);
					}
					return built;
				})()
			: list;
		const built: Block[][] = [];
		for (let index = first; index < entries.length; index++) pushEntry(built, entries[index], index);
		const before = new Map(prevLayout.turns.map((turn) => [startOf(turn), turn]));
		const reused = built.map((turn) => {
			const old = before.get(startOf(turn));
			return old && same(turn, old) ? old : turn;
		});
		const starts = new Set(reused.map(startOf));
		const cut = prevLayout.turns[0];
		if (cut && !starts.has(startOf(cut))) {
			const whole = reused.findLast((turn) => startOf(turn) < startOf(cut));
			if (whole) cutKeys.set(startOf(whole), keyOf(cut));
			cutKeys.delete(startOf(cut));
		}
		for (const [start, key] of cutKeys) if (starts.has(key) || !starts.has(start)) cutKeys.delete(start);
		prevItems = list.slice();
		prevAnnotated = hasAnnotations;
		prevLayout = { positions, prompts, turns: reused };
		return prevLayout;
	});

	const positions = $derived(layout.positions);
	const prompts = $derived(layout.prompts);
	const turns = $derived(layout.turns);

	// Render the newest turns first and older ones in idle time, so a long Chat paints without a long freeze.
	const initialBatch = 8;
	const idleBatch = 50;
	const keepRecent = 8;
	const hydrateAllUnder = 20;
	let limit = $state(initialBatch);
	const shown = $derived(turns.length > limit ? turns.slice(-limit) : turns);

	$effect(() => {
		if (!active || limit === Infinity || !turns.length) return;
		if (limit >= turns.length) {
			limit = Infinity;
			return;
		}
		return whenIdle(() => (limit += idleBatch));
	});

	let root = $state<HTMLElement>();
	const anchors = CSS.supports('overflow-anchor', 'auto');
	const top = $derived(shown.length ? startOf(shown[0]) : undefined);
	let settle: (() => void) | undefined;

	// Browsers that anchor scrolling still don't at offset 0, so turns added above would push the reader's place down.
	$effect.pre(() => {
		if (top === undefined) return;
		const scroller = untrack(() => root?.closest('.transcript'));
		if (!scroller?.clientHeight || (anchors && scroller.scrollTop)) return;
		const height = scroller.scrollHeight;
		settle = () => (scroller.scrollTop += scroller.scrollHeight - height);
	});

	$effect(() => {
		void top;
		settle?.();
		settle = undefined;
	});

	const near = new SvelteSet<number>();
	const pinned = new SvelteSet<number>();
	const interacted = new SvelteSet<number>();
	const heights = new Map<number, number>();
	let observer: IntersectionObserver | undefined;
	const observed = new Map<Element, number>();

	function setupObserver(container: HTMLElement) {
		if (typeof IntersectionObserver !== 'function') return;
		const scroller = container.closest<HTMLElement>('.transcript') ?? (container.parentElement && getComputedStyle(container.parentElement).overflowY !== 'visible' ? container.parentElement : null);
		const io = new IntersectionObserver(
			(entries) => {
				if (!active || !container.getClientRects().length) return;
				for (const entry of entries) {
					const key = observed.get(entry.target);
					if (key === undefined) continue;
					if (entry.isIntersecting) {
						near.add(key);
					} else {
						const h = (entry.target as HTMLElement).offsetHeight;
						if (h > 0) heights.set(key, h);
						near.delete(key);
					}
				}
			},
			{ root: scroller, rootMargin: '1200px 0px' }
		);
		observer = io;
		for (const el of observed.keys()) io.observe(el);
		return () => {
			io.disconnect();
			if (observer === io) observer = undefined;
		};
	}

	function observeTurn(key: number) {
		return (node: HTMLElement) => {
			observed.set(node, key);
			observer?.observe(node);
			return () => {
				observer?.unobserve(node);
				observed.delete(node);
			};
		};
	}

	function turnHasLive(turn: Block[]): boolean {
		for (const block of turn) {
			for (const entry of block.entries) {
				if (entry.kind === 'text' && entry.streaming) return true;
				if (entry.kind === 'html') return true;
				if ((entry.kind === 'command' || entry.kind === 'shell') && entry.status === 'running') return true;
				if (entry.kind === 'subagent' && (entry.status !== 'done' || path.includes(entry.id))) return true;
			}
		}
		return false;
	}

	function turnHasOutlined(turn: Block[]): boolean {
		if (outlined === undefined) return false;
		for (const block of turn) {
			if (positions.get(block.entries[0] as Item) === outlined) return true;
		}
		return false;
	}

	function isHydrated(turn: Block[], shownIndex: number, key: number): boolean {
		if (interacted.has(key) || turnHasLive(turn)) return true;
		if (hidden) return false;
		if (!loaded && turns.length <= hydrateAllUnder) return true;
		if (shownIndex >= shown.length - keepRecent) return true;
		if (near.has(key) || pinned.has(key)) return true;
		if (turnHasOutlined(turn)) return true;
		return false;
	}

	export function hasInteracted() {
		return interacted.size > 0;
	}

	function turnPreview(turn: Block[]): string {
		let text = '';
		for (const block of turn) {
			for (const entry of block.entries) {
				if (entry.kind === 'text' && entry.text) {
					if (text) text += '\n';
					text += entry.text;
				}
			}
		}
		return text;
	}

	let awaited = $state.raw<{ item: number; land: (node: HTMLElement) => void }>();

	$effect(() => {
		if (!awaited || awaited.item < loaded) return;
		const { item, land } = awaited;
		awaited = undefined;
		untrack(() => void reveal(item, land));
	});

	export async function reveal(item: number, land: (node: HTMLElement) => void) {
		if (item < loaded) {
			awaited = { item, land };
			return;
		}
		awaited = undefined;
		const target = items[item];
		const at = turns.findIndex((turn) => turn.some((block) => block.entries.includes(target)));
		if (at < 0) return;
		if (pinned.size > 24) {
			const keep = [...pinned].slice(-12);
			pinned.clear();
			for (const k of keep) pinned.add(k);
		}
		for (let offset = -1; offset <= 1; offset++) {
			const neighbor = turns[at + offset];
			if (neighbor) pinned.add(keyOf(neighbor));
		}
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

	/** The message under the pointer, or last tapped or focused, which shows when it was sent. */
	let pointed = $state<number>();

	function point(event: Event) {
		const at = (event.target as Element).closest<HTMLElement>('[data-item]')?.dataset.item;
		pointed = at === undefined ? undefined : Number(at);
	}

	function attachRoot(node: HTMLElement) {
		const keep = (element: Element | null) => {
			const turn = element?.closest('.turn');
			const key = turn && observed.get(turn);
			if (key != null) interacted.add(key);
		};
		const offClick = on(node, 'click', (event) => {
			copyFromClick(event);
			point(event);
			keep((event.target as Element).closest('[aria-expanded], summary'));
		});
		const offInput = on(node, 'input', (event) => keep(event.target as Element));
		// Browsers can report a mouse hovering where a phone was last tapped.
		const hovers = matchMedia('(hover: hover)');
		const offOver = on(node, 'pointerover', (event) => { if (hovers.matches && event.pointerType !== 'touch') point(event); });
		const offLeave = on(node, 'pointerleave', (event) => { if (event.pointerType !== 'touch') pointed = undefined; });
		const offFocus = on(node, 'focusin', point);
		const offObserver = setupObserver(node);
		return () => {
			offClick();
			offInput();
			offOver();
			offLeave();
			offFocus();
			offObserver?.();
		};
	}
</script>

{#snippet entry(item: Entry)}
	{#if item.kind === 'user'}
		{@const prompt = prompts.get(item)!}
		<User {item} {continued} first={prompt.number === 1} index={prompt.index} number={prompt.number} at={pointed === prompt.index ? item.at : undefined} {onrewind} onrestore={restorable?.has(prompt.index) ? onrestore : undefined} {onfork} />
	{:else if item.kind === 'text'}
		<Text {item} {active} />
		{#if item.at && item.phase === 'final' && pointed === positions.get(item)}<div class="sent"><SentAt at={item.at} /></div>{/if}
	{:else if item.kind === 'html'}
		{@const at = positions.get(item)}
		<Html {item} onerror={onrendererror && at !== undefined ? (message) => onrendererror?.(at, message) : undefined} />
	{:else if item.kind === 'media'}
		<Media {item} />
	{:else if item.kind === 'automation'}
		<AutomationItem id={item.id} message={item.message} {active} inChat />
	{:else if item.kind === 'draft'}
		<ChatDraft {thread} draftId={item.id} title={item.title} {active} {chats} {onchat} />
	{:else if item.kind === 'linked'}
		<LinkedChat linkedId={item.id} title={item.title} {active} {chats} {onchat} {onsource} />
	{:else if item.kind === 'copy'}
		<KeepTask copyId={item.id} task={item.task} {thread} {active} {chats} {onchat} {onsource} />
	{:else if item.kind === 'integration'}
		<IntegrationItem integrationId={item.id} name={item.name} {active} />
	{:else if item.kind === 'memory'}
		<MemoryItem memoryId={item.id} revision={item.revision} {active} />
	{:else if item.kind === 'identity'}
		<IdentityItem proposalId={item.id} {active} />
	{:else if item.kind === 'canvas'}
		<Canvas {item} {onkeep} />
	{:else if item.kind === 'shell'}
		<Shell {item} onexpand={onexpand && (() => onexpand(positions.get(item) ?? items.indexOf(item)))} />
	{:else if item.kind === 'notice'}
		<Notice {item} {agent} {resets} {onhandoff} />
	{:else if item.kind === 'setting'}
		{@const { setting, from, to, pending } = item.record}
		<div class="change">
			{names[setting]}{pending ? ' next turn' : ' changed'} · {label(setting, from)} → <strong>{label(setting, to)}</strong>
		</div>
	{:else if item.kind === 'questions'}
		<Questions record={item.record} />
	{:else if item.kind === 'report'}
		<Report report={item.record} />
	{/if}
{/snippet}

{#if loaded}<div class="earlier"><Loading label="Loading earlier messages…" /></div>{/if}
<div class="turns" bind:this={root} {@attach attachRoot}>
	{#each shown as turn, shownIndex (keyOf(turn))}
		{@const key = keyOf(turn)}
		{@const first = turn[0].entries[0]}
		{@const hydrated = isHydrated(turn, shownIndex, key)}
		{@const height = heights.get(key)}
		<div
			class="turn"
			class:dehydrated={!hydrated}
			data-user-message={first.kind === 'user' ? prompts.get(first)!.index : undefined}
			style:contain-intrinsic-block-size={height ? `auto ${height}px` : undefined}
			style:min-height={!hydrated && height ? `${height}px` : undefined}
			{@attach observeTurn(key)}
		>
			{#if hydrated}
				{#each turn as block, index (block.indices[0])}
					{@const at = positions.get(block.entries[0] as Item)}
					<div class="block" class:outlined={at !== undefined && at === outlined} data-item={at} style:margin-top={space(turn, index)}>
						{#if block.kind === 'spawn'}
							<Spawn subagents={block.entries.filter((item): item is Subagent => item.kind === 'subagent')} {path} main={main ?? items} {onopen} {onattend} />
						{:else if block.kind === 'rail'}
							<Calls items={block.entries.filter((item): item is Item => item.kind !== 'questions' && item.kind !== 'setting' && item.kind !== 'report')} activity={block === turns.at(-1)!.at(-1) ? activity : null} open={path.length > 0} {ondiff} {onkeep} onexpand={onexpand && ((item) => onexpand(positions.get(item) ?? items.indexOf(item)))} />
						{:else}
							{@render entry(block.entries[0])}
						{/if}
					</div>
				{/each}
				{#if first.kind === 'user' && onartifact}
					{@const artifacts = made?.get(prompts.get(first)!.index)}
					{#if artifacts?.length}<div class="block" style:margin-top="var(--space-4)"><Made {artifacts} {onartifact} /></div>{/if}
				{/if}
			{:else if !hidden}
				{#if first.kind === 'user'}
					{@const prompt = prompts.get(first)!}
					<section class="shell-user" aria-label="User message {prompt.number}">{first.text}</section>
				{/if}
				{@const preview = turnPreview(turn)}
				{#if preview}<div class="shell-body">{preview}</div>{/if}
			{/if}
		</div>
	{/each}
</div>

<style>
	.turns {
		display: block;
	}

	.earlier {
		display: flex;
		justify-content: center;
		padding-bottom: var(--space-6);
		font-family: var(--font-ui);
	}

	.turn + .turn {
		margin-top: var(--turn-gap);
	}

	.turn,
	.block {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.block:has(> .sent) {
		position: relative;
	}

	.sent {
		position: absolute;
		top: 100%;
		left: 0;
		display: flex;
		white-space: nowrap;
	}

	.shell-user {
		align-self: flex-end;
		max-width: 70%;
		padding: var(--space-3) var(--space-4);
		border-radius: var(--radius-lg);
		background: var(--surface-1);
		font-family: var(--font-ui);
		font-size: var(--font-size-chat);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	.shell-body {
		margin-top: 20px;
		font-family: var(--font-chat);
		font-size: var(--font-size-chat);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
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

</style>
