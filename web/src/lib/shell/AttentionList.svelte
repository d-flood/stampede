<script lang="ts">
	import { age } from '#lib/chat/sessions.ts';
	import { rigs } from '#lib/config.svelte.ts';
	import { DRAWER, ownerKey, type Attention, type ChatSummary, type Device, type Epic, type Item, type Project } from '#lib/device.svelte.ts';
	import Progress from '#lib/epics/Progress.svelte';
	import { counts } from '#lib/epics.svelte.ts';
	import type { Tile } from '#lib/projects.ts';
	import type { Cursor } from '#lib/files.svelte.ts';
	import { arrange, railRows, steady, type RailLayout, type Row, type Status, type Zones } from '#lib/shell/attention-list.ts';
	import ChatItem from '#lib/shell/ChatItem.svelte';
	import { loadPeek } from '#lib/shell/lazy.ts';
	import type Peek from '#lib/shell/Peek.svelte';
	import { linkTab } from '#lib/ui/link-tab.svelte.ts';
	import type { Side } from '#lib/split.ts';
	import type Tab from '#lib/ui/Tab.svelte';
	import TabIcon from '#lib/ui/TabIcon.svelte';
	import TabMarks from '#lib/ui/TabMarks.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Caret from '#lib/ui/Caret.svelte';
	import X from '~icons/ph/x';
	import Badge from '#lib/ui/Badge.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import NavList from '#lib/ui/NavList.svelte';
	import Popover from '#lib/ui/Popover.svelte';
	import { untrack, type ComponentProps, type Snippet } from 'svelte';
	import { on } from 'svelte/events';
	import Article from '~icons/ph/article';

	type Entry = {
		display: ComponentProps<typeof Tab>;
		menu: ComponentProps<typeof Menu>['items'];
		select(): void;
		close(): void;
		keydown(event: KeyboardEvent): void;
	};

	type Props = {
		rail?: RailLayout & {
			side: Side;
			entry(owner: string, id: string): Entry | undefined;
			grab(event: PointerEvent, id: string): void;
		};
		items: Attention[];
		chats: ChatSummary[];
		/** Root Projects in rail order. */
		projects: Project[];
		projectRow: Snippet<[Project, Snippet<[string]>, Map<string, number>]>;
		labels: Map<string, string>;
		tiles: Map<string, Tile[]>;
		epics: Record<string, Epic[]>;
		status(chat: ChatSummary): Status;
		/** Reads a Chat's transcript on demand when Peek opens. */
		transcript(chatId: string): Item[];
		device(projectId: string): Device;
		/** The Tab shown in the Focused Project's current pane. */
		shown?: string;
		sheet?: { peek?: string; open(id: string): void; close(): void };
		visible?: boolean;
		onattend(projectId: string, tabId: string): void;
		onfile?(projectId: string, path: string, cursor?: Cursor): boolean;
		/** Reports the Chat a Peek shows, or none once it closes. */
		onpeek?(chat?: ChatSummary): void;
	};

	let { rail, items, chats, projects, projectRow, labels, tiles, epics, status, transcript, device, shown, sheet, visible = true, onattend, onpeek, onfile }: Props = $props();

	let region = $state<HTMLElement>();
	let now = $state(Date.now());
	$effect(() => {
		if (!visible) return;
		now = Date.now();
		const timer = setInterval(() => (now = Date.now()), 60_000);
		return () => clearInterval(timer);
	});
	let held = $state.raw<Zones>();
	let pointer = false;
	let keyboard = false;
	let restoreKeyboard = false;
	let restoring = false;
	let outside = false;
	let before = new Map<string, DOMRect>();
	let peeking = $state<string>();
	/** The Tab the Peek's card shows, kept until the card unmounts so its handlers and teardown still see it. */
	let showing = $state<string>();
	let anchor = $state<HTMLElement>();
	let card = $state<Peek>();

	const named = (id: string) => (id === DRAWER ? 'Drawer' : (labels.get(id) ?? id));
	const arrangement = () => arrange({ items, chats, projects, tiles, epics, includeWaitingRuns: !sheet });
	const live = $derived(visible ? arrangement() : untrack(arrangement));
	const zones = $derived(held ? steady(held, live) : live);
	const rows = $derived([...zones.attention.flatMap((group) => group.rows), ...zones.others]);
	const drawerRows = $derived(zones.others.filter((row) => row.root === DRAWER));
	const peeked = $derived(showing === undefined ? undefined : rows.find((row) => row.tab === showing));
	const peekedChat = $derived(chats.find(({ id }) => id === showing));
	const open = $derived(peeking !== undefined && peekedChat?.id === peeking && (!sheet || sheet.peek === peeking));

	$effect(() => {
		if (!sheet) return;
		const id = sheet.peek;
		if (!id) {
			peeking = undefined;
			return;
		}
		if (!chats.some((chat) => chat.id === id)) {
			if (peeking === id) sheet.close();
			return;
		}
		if (peeking !== id) {
			const row = rows.find(({ tab }) => tab === id);
			if (row) untrack(() => beginPeek(row, false));
		}
	});

	$effect(() => {
		const chat = open ? peekedChat : undefined;
		if (!chat) return;
		onpeek?.(chat);
		return () => onpeek?.();
	});

	const moving = '[data-row], [data-flip]';

	/** Rows and the groups they nest in, keyed so a move can be traced across renders. */
	function movers() {
		if (!region) return [];
		return [...region.querySelectorAll<HTMLElement>(moving)].map((node) => ({ node, key: (node.dataset.row ?? node.dataset.flip)! }));
	}

	let expanded = $state<string[]>([]);

	function tree(project: Project) {
		const owned = new Map<string, number>();
		const lists = new Map<string, ReturnType<typeof railRows>>();
		for (const { id } of [project, ...(tiles.get(project.id) ?? [])]) {
			const list = railRows(id, project.id, zones.others.filter((row) => row.projectId === id), rail);
			if (!list.rows.length && !list.folded.length) continue;
			lists.set(id, list);
			owned.set(id, list.folded.length + list.rows.filter((row) => !rail || row.open || !row.run).length);
		}
		return { lists, owned };
	}

	function dragTab(row: Row) {
		return (node: HTMLElement) => on(node, 'pointerdown', (event) => {
			event.stopPropagation();
			if (rail?.focused === row.projectId && (event.target as Element).closest('.item:not(:disabled)')) rail.grab(event, row.tab);
		});
	}

	$effect.pre(() => {
		if (!visible) return;
		void zones;
		before = new Map(movers().map(({ node, key }) => [key, node.getBoundingClientRect()]));
	});

	$effect(() => {
		if (!visible) return;
		void zones;
		// A drag-to-reorder has already moved its rows into place.
		if (!region || region.closest('[data-sorting]')) return;
		const style = getComputedStyle(region);
		const duration = style.getPropertyValue('--dur-med').trim();
		const ms = parseFloat(duration) * (duration.endsWith('ms') ? 1 : 1000);
		if (!ms) return;
		const shifts = new Map<HTMLElement, { x: number; y: number }>();
		for (const { node, key } of movers()) {
			const was = before.get(key);
			const now = node.getBoundingClientRect();
			shifts.set(node, was ? { x: was.left - now.left, y: was.top - now.top } : { x: 0, y: 0 });
		}
		for (const [node, shift] of shifts) {
			// A nested node already rides along with its group's animation.
			const group = node.parentElement?.closest<HTMLElement>(moving);
			const carried = group ? shifts.get(group) : undefined;
			const x = shift.x - (carried?.x ?? 0);
			const y = shift.y - (carried?.y ?? 0);
			if (!x && !y) continue;
			node.animate([{ translate: `${x}px ${y}px` }, { translate: '0 0' }], { duration: ms, easing: style.getPropertyValue('--ease-out') });
		}
	});

	function hold() {
		held ??= zones;
	}

	function release() {
		if (!pointer && !keyboard && !peeking) held = undefined;
	}

	function peek(row: Row, fromKeyboard = false) {
		if (peeking === row.tab) return unpeek();
		if (!chats.some(({ id }) => id === row.tab)) return;
		if (sheet) {
			sheet.open(row.tab);
			return;
		}
		beginPeek(row, fromKeyboard);
	}

	function beginPeek(row: Row, fromKeyboard: boolean) {
		restoreKeyboard = fromKeyboard;
		outside = false;
		held = zones;
		anchor = region?.querySelector<HTMLElement>(`[data-row="${CSS.escape(row.key)}"]`) ?? undefined;
		showing = peeking = row.tab;
	}

	function unpeek() {
		peeking = undefined;
		sheet?.close();
	}

	/** Returns focus to the peeked row before letting the list re-sort, so a keyboard user's row stays put. */
	function restore(event: Event) {
		event.preventDefault();
		if (open) return;
		peeking = undefined;
		showing = undefined;
		if (!outside && visible) {
			restoring = true;
			anchor?.querySelector('button')?.focus();
			restoring = false;
		}
		keyboard = visible && !outside && restoreKeyboard && !!region?.contains(document.activeElement);
		release();
	}

	function attend(row: Row) {
		peeking = undefined;
		onattend(row.projectId, row.tab);
	}

	/** Opens a Peek when a touch rests on a row, and swallows the click its release would send. */
	function press(open: () => void) {
		return (node: HTMLElement) => {
			let timer: ReturnType<typeof setTimeout> | undefined;
			let start: { x: number; y: number } | undefined;
			let pressed = false;
			const cancel = () => {
				clearTimeout(timer);
				start = undefined;
			};
			const offs = [
				on(node, 'pointerdown', (event) => {
					pressed = false;
					if (event.pointerType === 'mouse') return;
					start = { x: event.clientX, y: event.clientY };
					timer = setTimeout(() => {
						pressed = true;
						open();
					}, 500);
				}),
				on(node, 'pointermove', (event) => {
					if (start && Math.hypot(event.clientX - start.x, event.clientY - start.y) > 8) cancel();
				}),
				on(node, 'pointerup', cancel),
				on(node, 'pointercancel', cancel),
				on(node, 'contextmenu', (event) => event.preventDefault()),
				on(node, 'click', (event) => {
					if (!pressed) return;
					pressed = false;
					event.preventDefault();
					event.stopPropagation();
				}, { capture: true })
			];
			return () => {
				cancel();
				for (const off of offs) off();
			};
		};
	}

	function keydown(event: KeyboardEvent) {
		const target = event.target as HTMLElement;
		if (event.key === ' ' && target.matches('[data-row] button.item:not([tabindex="-1"])')) {
			const row = rows.find(({ key }) => key === target.closest<HTMLElement>('[data-row]')!.dataset.row);
			if (!row?.chat) return;
			event.preventDefault();
			peek(row, true);
			return;
		}
		if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
		const active = document.activeElement;
		if (!active || !region) return;
		const buttons = [...region.querySelectorAll<HTMLElement>('li button:not([tabindex="-1"], .close button, :disabled)')].filter((button) => button.checkVisibility({ visibilityProperty: true }));
		const next =
			event.key === 'ArrowDown'
				? buttons.find((button) => active.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING)
				: buttons.findLast((button) => active.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_PRECEDING);
		if (!next) return;
		event.preventDefault();
		keyboard = true;
		hold();
		next.focus();
	}

	function markOf(row: Row) {
		return row.item?.status ?? (row.chat && !row.chat.dormant ? status(row.chat) : undefined);
	}

	function ageOf(row: Row) {
		const since = row.item ? row.item.since : row.chat?.statusSince;
		return since === undefined ? undefined : age(since, now);
	}
</script>

{#snippet entry(row: Row, rows: Row[], index: number, nested = false, action?: Entry, trigger?: Record<string, unknown>)}
	{@const chat = row.chat}
	{@const mark = markOf(row)}
	{@const why = nested ? undefined : row.item?.why}
	{@const peekable = !!chat}
	{@const isEpic = row.item && 'epic' in row.item}
	{@const title = chat ? (chat.title ?? chat.rig) : row.item && 'terminalId' in row.item ? (labels.get(row.projectId) ?? row.item.label) : row.item!.label}
	{@const tied = !!row.tile && rows[index - 1]?.tile?.id === row.tile.id}
	{@const continues = !!row.tile && rows[index + 1]?.tile?.id === row.tile.id}
	{#snippet worktree()}
		{#if tied}
			<span class="tie" class:continues></span>
		{:else}
			<span class="lead">
				{#if continues}<span class="down"></span>{/if}
				<span class="mark squircle">{row.tile!.mark}</span>
			</span>
		{/if}
	{/snippet}
	{#snippet epic()}<Article />{/snippet}
	<ChatItem
		{trigger}
		disabled={action?.display.closing}
		plain
		value={row.tab}
		agent={chat?.agent ?? rigs().find(({ name }) => name === row.item?.label)?.agent}
		lead={isEpic ? epic : row.tile && !nested ? worktree : undefined}
		{title}
		project={nested ? undefined : named(row.root)}
		detail={why?.text ?? (mark === 'working' ? chat?.activity || 'Working…' : undefined)}
		code={why?.code}
		failed={row.item?.failed}
		age={ageOf(row)}
		status={mark}
		fresh={!!chat && !chat.title}
		unseen={row.item?.status === 'done'}
		current={row.active ?? row.identity === shown}
		label="{title} in {named(row.projectId)}{row.item?.failed ? ' · failed' : mark ? ` · ${mark}` : ''}"
		onselect={action?.select ?? (() => attend(row))}
		onpeek={!sheet && peekable ? () => peek(row) : undefined}
	/>
{/snippet}

{#snippet running(row: Row, action?: Entry, trigger?: Record<string, unknown>)}
	{@const epic = row.run!}
	{@const tally = counts(epic)}
	{@const resolved = tally.merged + tally.skipped}
	<ListItem {...trigger} tabindex={0} element="button" aria-current={(row.active ?? row.identity === shown) || undefined} aria-label="Run {epic.slug} in {named(row.root)} · {resolved} of {epic.tickets.length} resolved" onclick={action?.select ?? (() => attend(row))}>
		<span class="slot"><Article /></span>
		<span class="run">
			<span class="caption"><span class="slug">Run {epic.slug}</span><span class="resolved">{resolved} of {epic.tickets.length}</span></span>
			<Progress {epic} />
		</span>
	</ListItem>
{/snippet}

{#snippet item(row: Row, rows: Row[], index: number, nested = false)}
	{@const identity = row.identity}
	{@const action = row.open ? rail?.entry(row.projectId, row.tab) : undefined}
	{#snippet button(props: Record<string, unknown>)}
		{#if row.run}
			{@render running(row, action, props)}
		{:else if row.chat || row.item}
			{@render entry(row, rows, index, nested, action, props)}
		{:else if action}
			{@const tab = action.display}
			<ListItem {...props} element="button" tabindex={0} disabled={tab.closing} aria-current={row.active || undefined}
				title={tab.tooltip ?? tab.label} onclick={action.select} onkeydown={action.keydown}>
				<span class="slot"><TabIcon variant={tab.variant} label={tab.label} /></span>
				<span class="slug" class:deleted={tab.deleted} class:ended={tab.ended}>{tab.label}{#if tab.against} · {tab.against}{/if}</span>
				<TabMarks dirty={tab.dirty} />
			</ListItem>
		{/if}
	{/snippet}
	<li data-row={row.key} class:tab={!!action} {@attach linkTab(identity)} {@attach sheet && !!row.chat && press(() => peek(row))} {@attach !!action && dragTab(row)}>
		{#if action && !action.display.closing}
			{@const tab = action.display}
			<div class="target">
				<Menu context items={action.menu}>
					{#snippet trigger(props)}{@render button(props)}{/snippet}
				</Menu>
			</div>
			<span class="close"><IconButton label="{tab.ended ? 'Dismiss' : 'Close'} {tab.label}" onclick={action.close}><X /></IconButton></span>
		{:else}
			{@render button({})}
		{/if}
	</li>
{/snippet}

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Arrow keys act on the focused row.) -->
<section
	bind:this={region}
	class={['list', sheet ? 'sheet' : 'rail']}
	aria-label="Attention list"
	onpointerenter={(event) => {
		if (event.pointerType === 'touch') return;
		pointer = true;
		hold();
	}}
	onpointerleave={() => ((pointer = false), release())}
	onpointercancel={() => ((pointer = false), release())}
	onfocusin={(event) => {
		if (restoring) return;
		if (!(event.target as HTMLElement).matches(':focus-visible')) return;
		keyboard = true;
		hold();
	}}
	onfocusout={(event) => {
		if (region?.contains(event.relatedTarget as Node | null)) return;
		keyboard = false;
		release();
	}}
	onkeydown={keydown}
>
	{#if zones.attention.length}
		<div class="zone" role="group" aria-label="Needs attention">
			<ListLabel element="h3">Needs attention{#if items.length}<Badge tone="waiting" small>{items.length}</Badge>{/if}</ListLabel>
			{#each zones.attention as group (group.projectId)}
				<div class="group">
					<NavList element="ul" aria-label={named(group.projectId)}>
						{#each group.rows as row, index (row.identity)}
							{@render item(row, group.rows, index)}
						{/each}
					</NavList>
				</div>
			{/each}
		</div>
	{/if}
	{#if drawerRows.length}
		<div class="zone" role="group" aria-label="Drawer">
			<ListLabel element="h3">Drawer</ListLabel>
			<NavList element="ul" aria-label="Chats in Drawer">
				{#each drawerRows as row, index (row.identity)}
					{@render item(row, drawerRows, index, true)}
				{/each}
			</NavList>
		</div>
	{/if}
	<ol class="projects">
		{#each projects as project (project.id)}
			{@const branch = tree(project)}
			{#snippet nested(owner: string)}
				{@const list = branch.lists.get(owner)}
				{#if list}
					{@const { rows, folded } = list}
					{@const open = expanded.includes(owner)}
					<NavList element="ul" aria-label="{rail?.others ? 'Tabs' : 'Chats'} in {named(owner)}">
						{#each rows as row, index (row.identity)}
							{#if row.side && row.side !== rows[index - 1]?.side}
								<ListLabel element="li">
									<span class:focused={row.side === rail?.side}>{row.side === 'left' ? 'Left' : 'Right'}</span>
									{#if row.side === rail?.side}<span>Focused</span>{/if}
								</ListLabel>
							{/if}
							{@render item(row, rows, index, true)}
						{/each}
						{#if folded.length}
							<li>
								<ListItem element="button" aria-expanded={open} onclick={() => expanded = open ? expanded.filter((id) => id !== owner) : [...expanded, owner]}>
									<Caret />{folded.length} {folded.length === 1 ? 'Tab' : 'Tabs'}
								</ListItem>
							</li>
							{#if open}
								{#each folded as row, index (row.identity)}
									{@render item(row, folded, index, true)}
								{/each}
							{/if}
						{/if}
					</NavList>
				{/if}
			{/snippet}
			{@render projectRow(project, nested, branch.owned)}
		{/each}
	</ol>
</section>

{#snippet peekCard()}
	{#if peeked && peekedChat}
		{@const row = peeked}
		{#snippet worktree()}<span class="mark squircle">{row.tile!.mark}</span>{/snippet}
		{#key peekedChat.id}
		{#await loadPeek() then { default: Peek }}
		<Peek
			bind:this={card}
			device={device(ownerKey(peekedChat))}
			chat={peekedChat}
			items={transcript(peekedChat.id)}
			status={markOf(row)}
			failed={row.item?.failed}
			project={named(row.projectId)}
			age={ageOf(row)}
			lead={row.tile ? worktree : undefined}
			onopen={() => attend(row)}
			onclose={unpeek}
			onfile={(path, cursor) => {
				if (onfile?.(row.projectId, path, cursor)) peeking = undefined;
			}}
		/>
		{/await}
		{/key}
	{/if}
{/snippet}

{#if sheet}
	<Dialog bind:open={() => open, (open) => open || unpeek()} sheet bare title="Peek" oncloseautofocus={restore}>{@render peekCard()}</Dialog>
{:else}
	<Popover
		bind:open={() => open, (open) => open || unpeek()}
		label="Peek"
		{anchor}
		side="right"
		align="start"
		offset={12}
		width="var(--peek)"
		trapFocus={false}
		flush
		onopenautofocus={(event) => {
			event.preventDefault();
			card?.focus();
		}}
		oncloseautofocus={restore}
		oninteractoutside={(event) => { if (!anchor?.contains(event.target as Node)) outside = true; }}
	>
		{@render peekCard()}
	</Popover>
{/if}

<style>
	.list {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
	}

	li[data-row] {
		contain: layout style;
	}

	.zone {
		padding-left: var(--lane);
	}

	.projects {
		display: flex;
		flex-direction: column;
		gap: var(--space-4);
		margin: 0;
		padding: 0;
		list-style: none;
	}

	.zone + .projects {
		padding-top: var(--space-6);
		border-top: var(--border-width) solid var(--border);
	}

	/* A long press peeks, so it mustn't select text or raise the system's callout. */
	.sheet li {
		-webkit-touch-callout: none;
		user-select: none;
	}

	.zone,
	.group {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.group + .group {
		margin-top: var(--space-2);
	}

	.tab {
		display: flex;
		align-items: center;
	}

	.target {
		container: rail-tab / inline-size;
		flex: 1;
		min-width: 0;
	}

	.close {
		display: flex;
	}

	@media (hover: hover) {
		.tab:not(:hover, :focus-within) .close {
			display: none;
		}
	}

	.focused {
		color: var(--color-fg);
		font-weight: 600;
	}

	.deleted {
		text-decoration: line-through;
	}

	.ended {
		color: var(--muted-fg);
		font-style: italic;
	}

	.slot {
		display: inline-grid;
		flex: none;
		place-items: center;
		width: 1.25em;
		height: 1.25em;
	}

	.run {
		display: flex;
		flex: 1;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
		padding-block: var(--space-1);
	}

	.caption {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}

	.slug {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.caption .slug {
		flex-basis: calc(2 * var(--space-8));
	}

	.resolved {
		flex: none;
		color: var(--status-done);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
	}

	li:global([data-linked]) :global(.item) {
		box-shadow: inset 0 0 0 var(--border-width) var(--selected-border);
	}

	.lead,
	.tie {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 100%;
		height: 100%;
	}

	.mark {
		position: relative;
		z-index: 1;
		display: grid;
		place-items: center;
		box-sizing: border-box;
		width: 100%;
		height: 100%;
		border: var(--border-width) solid var(--muted-fg);
		border-radius: 40%;
		background: var(--surface-1);
		color: var(--color-fg);
		font-size: calc(var(--font-size-sm) - 2px);
		font-weight: 700;
		line-height: 1;
	}

	/* Each line spans its row from the row's own edges, so it ties rows of any height; the bottom bridges NavList's gap. */
	.down,
	.tie::before,
	.continues::after {
		content: '';
		position: absolute;
		border-left: var(--border-width) solid var(--border-strong);
	}

	.down {
		top: 50%;
		bottom: calc(-1 * var(--space-1));
	}

	.continues::after {
		top: 0;
		bottom: calc(-1 * var(--space-1));
	}

	.tie::before {
		top: 0;
		bottom: 50%;
		width: var(--space-2);
		border-bottom: var(--border-width) solid var(--border-strong);
		border-bottom-left-radius: var(--radius-md);
		translate: calc(50% - var(--border-width) / 2) 0;
	}
</style>
