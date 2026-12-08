<script lang="ts" module>
	import { SvelteSet } from 'svelte/reactivity';

	const opened = new SvelteSet<string>();
</script>

<script lang="ts">
	import { age } from '#lib/chat/sessions.ts';
	import { rigs } from '#lib/config.svelte.ts';
	import type { Attention, ChatSummary, Device, Epic, Item, Project } from '#lib/device.svelte.ts';
	import Progress from '#lib/epics/Progress.svelte';
	import { counts } from '#lib/epics.svelte.ts';
	import type { Tile } from '#lib/projects.ts';
	import { closePhonePeek, openPhonePeek, phonePeek } from '#lib/phone.svelte.ts';
	import type { Cursor } from '#lib/files.svelte.ts';
	import { arrange, steady, visibleRows, type Group, type Row, type Status, type Zones } from '#lib/shell/attention-list.ts';
	import ChatItem from '#lib/shell/ChatItem.svelte';
	import Peek from '#lib/shell/Peek.svelte';
	import ProjectIcon from '#lib/shell/ProjectIcon.svelte';
	import Badge from '#lib/ui/Badge.svelte';
	import Caret from '#lib/ui/Caret.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import NavList from '#lib/ui/NavList.svelte';
	import Popover from '#lib/ui/Popover.svelte';
	import { untrack } from 'svelte';
	import { on } from 'svelte/events';
	import Article from '~icons/ph/article';
	import CheckBold from '~icons/ph/check-bold';

	type Props = {
		items: Attention[];
		chats: ChatSummary[];
		/** Root Projects in rail order. */
		projects: Project[];
		labels: Map<string, string>;
		tiles: Map<string, Tile[]>;
		epics: Record<string, Epic[]>;
		status(chat: ChatSummary): Status;
		/** Each Chat's transcript, as far as the Device has it. */
		transcripts: Record<string, Item[]>;
		device(projectId: string): Device;
		/** The Tab shown in the Focused Project's current pane. */
		shown?: string;
		/** `sheet` fills the phone's Projects sheet; `dropdown` shows only Needs attention. */
		variant?: 'rail' | 'sheet' | 'dropdown';
		visible?: boolean;
		onattend(projectId: string, tabId: string): void;
		onfocus(projectId: string): void;
		onfile?(projectId: string, path: string, cursor?: Cursor): boolean;
		/** Reports the Chat a Peek shows, or none once it closes. */
		onpeek?(chat?: ChatSummary): void;
	};

	let { items, chats, projects, labels, tiles, epics, status, transcripts, device, shown, variant = 'rail', visible = true, onattend, onfocus, onpeek, onfile }: Props = $props();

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

	const arrangement = () => arrange({ items, chats, projects, tiles, status, shown });
	const live = $derived(visible ? arrangement() : untrack(arrangement));
	const zones = $derived(held ? steady(held, live) : live);
	const attended = $derived(new Set(zones.attention.map(({ projectId }) => projectId)));
	const rows = $derived([...zones.attention, ...zones.others].flatMap((group) => group.rows));
	const peeked = $derived(showing === undefined ? undefined : rows.find((row) => row.tab === showing));
	const peekedChat = $derived(chats.find(({ id }) => id === showing));
	const open = $derived(peeking !== undefined && peekedChat?.id === peeking && (variant !== 'sheet' || phonePeek() === peeking));

	$effect(() => {
		if (variant !== 'sheet') return;
		const id = phonePeek();
		if (!id) {
			peeking = undefined;
			return;
		}
		if (!chats.some((chat) => chat.id === id)) {
			if (peeking === id) closePhonePeek();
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

	$effect.pre(() => {
		if (!visible) return;
		void zones;
		if (region) before = new Map([...region.querySelectorAll<HTMLElement>('[data-row]')].map((row) => [row.dataset.row!, row.getBoundingClientRect()]));
	});

	$effect(() => {
		if (!visible) return;
		void zones;
		if (!region) return;
		const style = getComputedStyle(region);
		const duration = style.getPropertyValue('--dur-med').trim();
		const ms = parseFloat(duration) * (duration.endsWith('ms') ? 1 : 1000);
		if (!ms) return;
		for (const row of region.querySelectorAll<HTMLElement>('[data-row]')) {
			const was = before.get(row.dataset.row!);
			const now = row.getBoundingClientRect();
			if (!was || (was.left === now.left && was.top === now.top)) continue;
			row.animate([{ translate: `${was.left - now.left}px ${was.top - now.top}px` }, { translate: '0 0' }], { duration: ms, easing: style.getPropertyValue('--ease-out') });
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
		if (variant === 'sheet') {
			void openPhonePeek(row.tab);
			return;
		}
		beginPeek(row, fromKeyboard);
	}

	function beginPeek(row: Row, fromKeyboard: boolean) {
		restoreKeyboard = fromKeyboard;
		outside = false;
		hold();
		anchor = region?.querySelector<HTMLElement>(`[data-row="${CSS.escape(row.tab)}"]`) ?? undefined;
		showing = peeking = row.tab;
	}

	function unpeek() {
		peeking = undefined;
		if (variant === 'sheet') void closePhonePeek();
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
		if (event.key === ' ' && variant !== 'dropdown' && target.matches('[data-row] button:not([tabindex="-1"])')) {
			const row = rows.find(({ tab }) => tab === target.closest<HTMLElement>('[data-row]')!.dataset.row);
			if (!row?.chat) return;
			event.preventDefault();
			peek(row, true);
			return;
		}
		if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
		const active = document.activeElement;
		if (!active || !region) return;
		const buttons = [...region.querySelectorAll<HTMLElement>('li button:not([tabindex="-1"])')];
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

	function toggle(projectId: string) {
		if (opened.has(projectId)) opened.delete(projectId);
		else opened.add(projectId);
	}
</script>

{#snippet entry(row: Row, rows: Row[], index: number)}
	{@const chat = row.chat}
	{@const mark = markOf(row)}
	{@const peekable = variant !== 'dropdown' && !!chat}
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
	<li data-row={row.tab} {@attach variant === 'sheet' && peekable && press(() => peek(row))}>
		<ChatItem
			plain
			value={row.tab}
			agent={chat?.agent ?? rigs().find(({ name }) => name === row.item?.label)?.agent}
			lead={isEpic ? epic : row.tile ? worktree : undefined}
			{title}
			detail={row.item?.why?.text ?? (mark === 'working' ? chat?.activity : undefined)}
			code={row.item?.why?.code}
			failed={row.item?.failed}
			age={ageOf(row)}
			status={mark}
			fresh={!!chat && !chat.title}
			unseen={row.item?.status === 'done'}
			current={row.tab === shown}
			label="{title} in {labels.get(row.projectId) ?? row.projectId}{row.item?.failed ? ' · failed' : mark ? ` · ${mark}` : ''}"
			onselect={() => attend(row)}
			onpeek={variant === 'rail' && peekable ? () => peek(row) : undefined}
		/>
	</li>
{/snippet}

{#snippet section(group: Group, first: boolean)}
	{@const project = projects.find(({ id }) => id === group.projectId)}
	{@const label = labels.get(group.projectId) ?? group.projectId}
	{@const runs = first ? (epics[group.projectId] ?? []).filter((epic) => epic.run && !epic.archived) : []}
	{@const open = opened.has(group.projectId)}
	{@const visible = visibleRows(group, open)}
	<div class="group">
		<ListItem element="button" onclick={() => onfocus(group.projectId)}>
			<span class="slot square squircle">{#if project}<ProjectIcon {project} />{/if}</span>
			<span class="name">{label}</span>
		</ListItem>
		{#each runs as epic (epic.slug)}
			{@const tally = counts(epic)}
			<div class="run" title="Run {epic.slug}: {tally.merged + tally.skipped} of {epic.tickets.length} resolved">
				<span class="caption"><span class="slug">Run {epic.slug}</span><span class="resolved">{tally.merged + tally.skipped} of {epic.tickets.length}</span></span>
				<Progress {epic} />
			</div>
		{/each}
		<NavList element="ul" aria-label={label}>
			{#each visible as row, index (row.tab)}
				{@render entry(row, visible, index)}
			{/each}
			{#if group.folded.length}
				<li>
					<ListItem element="button" aria-expanded={open} onclick={() => toggle(group.projectId)}>
						<span class="slot"></span><span class="more">{group.folded.length} more</span><Caret />
					</ListItem>
				</li>
			{/if}
		</NavList>
	</div>
{/snippet}

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Arrow keys act on the focused row.) -->
<section
	bind:this={region}
	class={['list', variant]}
	aria-label="Attention list"
	onpointerenter={() => ((pointer = true), hold())}
	onpointerleave={() => ((pointer = false), release())}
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
	<div class="zone" role="group" aria-label="Needs attention">
		<ListLabel element="h3">Needs attention{#if items.length}<Badge tone="waiting" small>{items.length}</Badge>{/if}</ListLabel>
		{#each zones.attention as group (group.projectId)}
			{@render section(group, true)}
		{:else}
			<p class="clear"><span class="slot"><CheckBold /></span>All clear</p>
		{/each}
	</div>
	{#if zones.others.length && variant !== 'dropdown'}
		<div class="zone others" role="group" aria-label="Other chats">
			<ListLabel element="h3">Other chats</ListLabel>
			{#each zones.others as group (group.projectId)}
				{@render section(group, !attended.has(group.projectId))}
			{/each}
		</div>
	{/if}
</section>

{#snippet peekCard()}
	{#if peeked && peekedChat}
		{@const row = peeked}
		{#snippet worktree()}<span class="mark squircle">{row.tile!.mark}</span>{/snippet}
		{#key peekedChat.id}
		<Peek
			bind:this={card}
			device={device(peekedChat.projectId)}
			chat={peekedChat}
			items={transcripts[peekedChat.id] ?? []}
			status={markOf(row)}
			failed={row.item?.failed}
			project={labels.get(row.projectId) ?? row.projectId}
			age={ageOf(row)}
			lead={row.tile ? worktree : undefined}
			onopen={() => attend(row)}
			onclose={unpeek}
			onfile={(path, cursor) => {
				if (onfile?.(row.projectId, path, cursor)) peeking = undefined;
			}}
		/>
		{/key}
	{/if}
{/snippet}

{#if variant === 'sheet'}
	<Dialog bind:open={() => open, (open) => open || unpeek()} sheet bare title="Peek" oncloseautofocus={restore}>{@render peekCard()}</Dialog>
{:else if variant === 'rail'}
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
		flex: 1;
		flex-direction: column;
		gap: var(--space-3);
		box-sizing: border-box;
		width: var(--attention-list);
		min-height: 0;
		padding: var(--space-2) var(--space-2) var(--space-2) 0;
		overflow-y: auto;
		overscroll-behavior: contain;
	}

	.sheet {
		width: auto;
		padding-right: var(--space-3);
	}

	.dropdown {
		width: auto;
		padding: var(--space-1);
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

	.others {
		padding-top: var(--space-3);
		border-top: var(--border-width) solid var(--border);
	}

	.slot {
		display: inline-grid;
		flex: none;
		place-items: center;
		width: 1.25em;
		height: 1.25em;
	}

	.square {
		box-sizing: border-box;
		overflow: hidden;
		border: var(--border-width) solid var(--border-strong);
		border-radius: 40%;
		font-size: calc(var(--font-size-sm) - 2px);
	}

	.name {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		font-weight: 600;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.run {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		padding: 0 var(--space-2) var(--space-1) calc(var(--space-2) + 1.25em + var(--space-2));
	}

	.caption {
		display: flex;
		gap: var(--space-2);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.slug {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.resolved {
		flex: none;
		color: var(--status-done);
		font-variant-numeric: tabular-nums;
	}

	.more {
		flex: 1;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.clear {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		min-height: var(--target-min);
		margin: 0;
		padding: 0 var(--space-2);
		color: var(--muted-fg);
	}

	.clear .slot {
		color: var(--status-done);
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
