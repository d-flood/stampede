<script lang="ts">
	import type { Epic, Project } from '#lib/device.svelte.ts';
	import { home } from '#lib/assistants.svelte.ts';
	import { HOME } from '#lib/owner.ts';
	import { hostName } from '#lib/config.svelte.ts';
	import type { Trunk } from '#lib/git.ts';
	import type { Tile } from '#lib/projects.ts';
	import ProjectRow from '#lib/shell/ProjectRow.svelte';
	import { projectRail, selectRailWidth } from '#lib/sidebar.svelte.ts';
	import Counted from '#lib/ui/Counted.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Resizer from '#lib/ui/Resizer.svelte';
	import { sortable } from '#lib/ui/sortable.ts';
	import type { Snippet } from 'svelte';
	import CaretDoubleLeft from '~icons/ph/caret-double-left';
	import CaretDoubleRight from '~icons/ph/caret-double-right';
	import Plus from '~icons/ph/plus';

	type Props = {
		open?: boolean;
		projects: Project[];
		labels: Map<string, string>;
		worktrees: Map<string, Tile[]>;
		epics: Record<string, Epic[]>;
		roots: Set<string>;
		working: Set<string>;
		background: Set<string>;
		needs: Map<string, number>;
		trunks: Record<string, Trunk>;
		focused?: string;
		onfocus(id: string): void;
		onreorder(order: string[]): void;
		onclose(id: string): void;
		ondelete(id: string): void;
		onworktree(project: Project): void;
		onmenu(id: string): void;
		onpick(): void;
		onicon(project: Project): void;
		actions?: Snippet;
		tabList?: Snippet<[string, () => void]>;
		meters?: Snippet;
		attention?: Snippet;
		/** The Attention list shown while expanded, given each Project's row to nest its Chats under, in rail order. */
		list?: Snippet<[Snippet<[Project | undefined, Snippet<[string]>, Map<string, number>]>, Project[]]>;
		/** Root Projects whose rows in the expanded rail are collapsed. */
		folded?: string[];
		/** Fills the phone's Projects sheet, always expanded and never reordering. */
		phone?: boolean;
		/** Whether the Sidebar sits directly beside it, with no gutter between. */
		adjacent?: boolean;
	};

	let { open = $bindable(false), folded = $bindable([]), phone = false, adjacent = false, projects, labels, worktrees, epics, roots, working, background, needs, trunks, focused, onfocus, onreorder, onclose, ondelete, onworktree, onmenu, onpick, onicon, actions, tabList, meters, attention, list }: Props = $props();

	const waiting = $derived([...needs.values()].reduce((sum, count) => sum + count, 0));

	const id = $props.id();
	let viewport = $state(window.innerWidth);
	let dragging = $state(false);
	const maximum = $derived(Math.min(560, viewport * 0.4));
	const minimum = $derived(Math.min(200, maximum));
	const size = $derived(Math.min(maximum, Math.max(minimum, projectRail.width ?? 288)));

	function fold(id: string, unfolded: boolean) {
		folded = [...folded.filter((other) => other !== id && (other === HOME || projects.some((project) => project.id === other))), ...(unfolded ? [] : [id])];
	}
</script>

{#snippet row(project: Project | undefined, wide: boolean, rows?: Snippet<[string]>, owned?: Map<string, number>)}
	{@const id = project?.id ?? HOME}
	<ProjectRow
		{project}
		label={project ? labels.get(id) ?? project.path : 'Home'}
		{labels}
		tiles={worktrees.get(id) ?? []}
		epics={epics[id] ?? []}
		root={roots.has(id)}
		working={working.has(id)}
		background={background.has(id)}
		needs={needs.get(id) ?? 0}
		trunk={trunks[id]}
		{focused}
		{wide}
		tabList={project || home() ? tabList : undefined}
		shown={!folded.includes(id)}
		{owned}
		onfold={(unfolded) => fold(id, unfolded)}
		{onfocus}
		{onclose}
		{ondelete}
		{onworktree}
		{onmenu}
		{onicon}
		children={rows}
	/>
{/snippet}

{#snippet group(project: Project | undefined, rows: Snippet<[string]>, owned: Map<string, number>)}
	{@render row(project, true, rows, owned)}
{/snippet}

<svelte:window bind:innerWidth={viewport} />

<div class="rail" class:open class:phone>
	<nav {id} aria-label="Projects" class:dragging style:width={open && !phone ? `${size}px` : undefined}>
		{#if open || phone}
			{#if !phone}
				<header>
					<h2>Projects{#if hostName()}{' '}<span class="host">{hostName()}</span>{/if}</h2>
					<IconButton label="Collapse project rail" aria-expanded="true" onclick={() => (open = false)}><CaretDoubleLeft /></IconButton>
				</header>
			{/if}
			{#if actions}<div class="actions">{@render actions()}</div>{/if}
			<div class="tree" {@attach !phone && sortable({ onreorder })}>
				{@render list?.(group, projects)}
				<button class="add wide" onclick={onpick}><span class="plus squircle"><Plus /></span>Open Project</button>
			</div>
		{:else}
			<div class="top">
				<Counted count={waiting} title="{waiting} {waiting === 1 ? 'needs' : 'need'} attention">
					<IconButton label="Expand project rail" aria-expanded="false" onclick={() => (open = true)}><CaretDoubleRight /></IconButton>
				</Counted>
			</div>
			{#if actions}<div class="actions">{@render actions()}</div>{/if}
			<ol {@attach sortable({ onreorder })}>
				{@render row(undefined, false)}
				{#each projects as project (project.id)}{@render row(project, false)}{/each}
			</ol>
			<button class="add plus squircle" title="Open Project" aria-label="Open Project" onclick={onpick}>
				<Plus />
			</button>
		{/if}
		{#if attention}
			<span class="fill"></span>
			{#if open}{@render meters?.()}{/if}
			<div class="foot">{@render attention()}</div>
		{/if}
	</nav>
	{#if open && !phone}
		<Resizer label="Resize project rail" controls={id} {size} {minimum} {maximum} flush={adjacent} bind:dragging onresize={selectRailWidth} />
	{/if}
</div>

<style>
	.rail {
		position: relative;
		display: flex;
		flex: none;
	}

	nav {
		display: flex;
		flex: none;
		flex-direction: column;
		min-height: 0;
		gap: var(--space-2);
		box-sizing: border-box;
		width: calc(var(--tile) + var(--space-4) + var(--space-3));
		padding: var(--space-2) var(--space-3) var(--space-2) var(--space-4);
		overflow: hidden;
		contain: layout style paint;
		user-select: none;
		transition: width var(--dur-med) var(--ease-out);
	}

	.dragging {
		transition: none;
	}

	.rail:not(.phone) {
		background: var(--canvas);
	}

	.rail:not(.phone) nav {
		padding-block: var(--space-4);
	}

	.open:not(.phone) nav {
		padding-inline: var(--space-6) var(--space-4);
	}

	.phone {
		flex: 1;
		min-height: 0;
	}

	.phone nav {
		flex: 1;
		width: auto;
		min-width: 0;
	}

	.actions {
		display: flex;
		flex: none;
		flex-direction: column;
		align-items: center;
		gap: var(--space-1);
	}

	.open .actions,
	.phone .actions {
		flex-direction: row;
		flex-wrap: wrap;
	}

	.top {
		display: flex;
		flex: none;
		align-self: flex-end;
		justify-content: center;
		width: var(--tile);
	}

	header {
		display: flex;
		flex: none;
		align-items: center;
		gap: var(--space-2);
		min-height: calc(var(--target-min) + var(--space-1));
	}

	h2 {
		display: flex;
		flex: 1;
		align-items: baseline;
		gap: var(--space-2);
		min-width: 0;
		margin: 0;
		font-size: var(--font-size-lg);
		white-space: nowrap;
	}

	.host {
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-weight: 400;
		text-overflow: ellipsis;
	}

	ol,
	.tree {
		display: flex;
		flex-direction: column;
		min-height: 0;
		margin: calc(-1 * var(--space-1)) calc(-1 * var(--space-3)) calc(-1 * var(--space-1)) calc(-1 * var(--space-4));
		padding: var(--space-1) var(--space-3) var(--space-1) var(--space-4);
		overflow-y: auto;
		scrollbar-width: none;
	}

	ol {
		gap: var(--space-3);
		list-style: none;
	}

	.tree {
		--lane: var(--space-4);
		flex: 0 1 auto;
		gap: var(--space-1);
		overscroll-behavior: contain;
		contain: layout style;
	}

	.phone .tree {
		flex: 1;
	}

	.add {
		display: inline-flex;
		flex: none;
		align-self: flex-start;
		align-items: center;
		box-sizing: border-box;
		padding: 0;
		border: var(--border-width) solid transparent;
		border-radius: var(--radius-tile);
		background: none;
		color: var(--muted-fg);
		font: inherit;
		cursor: pointer;
	}

	.add:hover {
		background: var(--hover);
		color: var(--color-fg);
	}

	.add:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	.wide {
		align-self: stretch;
		gap: var(--space-3);
		margin-top: var(--space-1);
		text-align: start;
	}

	.plus {
		display: inline-flex;
		flex: none;
		align-items: center;
		justify-content: center;
		box-sizing: border-box;
		width: var(--tile);
		height: var(--tile);
		border-radius: var(--radius-tile);
	}

	.plus :global(svg) {
		flex: none;
		font-size: var(--font-size-lg);
	}

	@supports (corner-shape: squircle) {
		.plus {
			border-radius: calc(var(--tile) * 0.42);
		}
	}

	.fill {
		flex: 1;
	}

	.open .foot {
		flex-direction: row;
		width: auto;
		gap: var(--space-3);
	}

	.open .foot > :global(:last-child) {
		margin-left: auto;
	}

	.foot {
		display: flex;
		flex: none;
		flex-direction: column;
		align-items: center;
		gap: 2px;
		box-sizing: border-box;
		width: var(--tile);
		padding: 3px 0;
	}
</style>
