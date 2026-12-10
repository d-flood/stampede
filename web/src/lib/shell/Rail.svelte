<script lang="ts">
	import type { Epic, Project } from '#lib/device.svelte.ts';
	import { hostName } from '#lib/config.svelte.ts';
	import type { Trunk } from '#lib/git.ts';
	import type { Tile } from '#lib/projects.ts';
	import ProjectRow from '#lib/shell/ProjectRow.svelte';
	import Counted from '#lib/ui/Counted.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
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
		onsetup(id: string): void;
		onworktree(project: Project): void;
		onmenu(id: string): void;
		onpick(): void;
		onicon(project: Project): void;
		attention?: Snippet;
		/** The Attention list shown while expanded, given each Project's row to nest its Chats under, in rail order. */
		list?: Snippet<[Snippet<[Project, Snippet<[string]>, Map<string, number>]>, Project[]]>;
		/** Root Projects whose rows in the expanded rail are collapsed. */
		folded?: string[];
		/** Fills the phone's Projects sheet, always expanded and never reordering. */
		phone?: boolean;
	};

	let { open = $bindable(false), folded = $bindable([]), phone = false, projects, labels, worktrees, epics, roots, working, background, needs, trunks, focused, onfocus, onreorder, onclose, ondelete, onsetup, onworktree, onmenu, onpick, onicon, attention, list }: Props = $props();

	let surface = $state<HTMLElement>();
	let drag = $state<{ id: string; y: number; order: string[]; moved: boolean }>();
	const waiting = $derived([...needs.values()].reduce((sum, count) => sum + count, 0));
	let dragged = false;

	const shown = $derived(
		drag ? drag.order.flatMap((id) => projects.filter((project) => project.id === id)) : projects
	);

	function pointerdown(event: PointerEvent) {
		const id = (event.target as HTMLElement).closest<HTMLElement>('[data-project]')?.dataset.project;
		if (!id || event.button !== 0) return;
		drag = { id, y: event.clientY, order: projects.map((project) => project.id), moved: false };
		dragged = false;
		window.addEventListener('pointermove', pointermove);
		window.addEventListener('pointerup', end);
		window.addEventListener('pointercancel', end);
	}

	function pointermove(event: PointerEvent) {
		if (!drag || (!drag.moved && Math.abs(event.clientY - drag.y) < 4)) return;
		drag.moved = true;
		const id = drag.id;
		const others = drag.order.filter((other) => other !== id);
		const above = [...surface!.querySelectorAll<HTMLElement>('[data-project]')].filter((row) => {
			const { top, height } = row.getBoundingClientRect();
			return row.dataset.project !== id && event.clientY > top + height / 2;
		}).length;
		drag.order = [...others.slice(0, above), id, ...others.slice(above)];
	}

	function end(event: PointerEvent) {
		window.removeEventListener('pointermove', pointermove);
		window.removeEventListener('pointerup', end);
		window.removeEventListener('pointercancel', end);
		if (drag?.moved) {
			dragged = true;
			setTimeout(() => (dragged = false));
			if (event.type === 'pointerup') onreorder(drag.order);
		}
		drag = undefined;
	}

	function fold(id: string, unfolded: boolean) {
		folded = [...folded.filter((other) => other !== id && projects.some((project) => project.id === other)), ...(unfolded ? [] : [id])];
	}
</script>

{#snippet row(project: Project, wide: boolean, rows?: Snippet<[string]>, owned?: Map<string, number>)}
	<ProjectRow
		{project}
		label={labels.get(project.id) ?? project.path}
		{labels}
		tiles={worktrees.get(project.id) ?? []}
		epics={epics[project.id] ?? []}
		root={roots.has(project.id)}
		working={working.has(project.id)}
		background={background.has(project.id)}
		needs={needs.get(project.id) ?? 0}
		trunk={trunks[project.id]}
		{focused}
		dragging={!!drag?.moved && drag.id === project.id}
		{wide}
		shown={!folded.includes(project.id)}
		{owned}
		onfold={(unfolded) => fold(project.id, unfolded)}
		onfocus={(id) => {
			if (!dragged) onfocus(id);
		}}
		{onclose}
		{ondelete}
		{onsetup}
		{onworktree}
		{onmenu}
		{onicon}
		children={rows}
	/>
{/snippet}

{#snippet group(project: Project, rows: Snippet<[string]>, owned: Map<string, number>)}
	{@render row(project, true, rows, owned)}
{/snippet}

<div class="rail" class:open class:phone>
	<nav aria-label="Projects">
		{#if open || phone}
			{#if !phone}
				<header>
					<h2>Projects{#if hostName()}{' '}<span class="host">{hostName()}</span>{/if}</h2>
					<IconButton label="Collapse project rail" aria-expanded="true" onclick={() => (open = false)}><CaretDoubleLeft /></IconButton>
				</header>
			{/if}
			<!-- svelte-ignore a11y_no_static_element_interactions (Dragging a Project's row reorders the rail.) -->
			<div class="tree" bind:this={surface} onpointerdown={phone ? undefined : pointerdown}>
				{@render list?.(group, shown)}
				<button class="add wide" onclick={onpick}><span class="plus squircle"><Plus /></span>Open Project</button>
			</div>
		{:else}
			<div class="top">
				{#if projects.length}
					<Counted count={waiting} title="{waiting} {waiting === 1 ? 'needs' : 'need'} attention">
						<IconButton label="Expand project rail" aria-expanded="false" onclick={() => (open = true)}><CaretDoubleRight /></IconButton>
					</Counted>
				{/if}
			</div>
			<ol bind:this={surface} onpointerdown={pointerdown}>
				{#each shown as project (project.id)}{@render row(project, false)}{/each}
			</ol>
			<button class="add plus squircle" title="Open Project" aria-label="Open Project" onclick={onpick}>
				<Plus />
			</button>
		{/if}
		{#if attention}
			<span class="fill"></span>
			<div class="foot">{@render attention()}</div>
		{/if}
	</nav>
</div>

<style>
	.rail {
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
		user-select: none;
		transition: width var(--dur-med) var(--ease-out);
	}

	.open nav {
		width: calc(var(--tile) + var(--space-4) + var(--space-3) + var(--attention-list));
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
		min-height: var(--target-min);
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
	}

	ol {
		gap: var(--space-3);
		list-style: none;
		scrollbar-width: none;
	}

	/* Indents everything below a Project's icon to where its name starts. */
	.tree {
		--lane: calc(var(--tile) + var(--space-3));
		flex: 0 1 auto;
		gap: var(--space-1);
		overscroll-behavior: contain;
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
		transition:
			background var(--dur-fast),
			color var(--dur-fast);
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
