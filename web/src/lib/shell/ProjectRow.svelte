<script lang="ts">
	import type { Epic, Project } from '#lib/device.svelte.ts';
	import { counts } from '#lib/epics.svelte.ts';
	import { form } from '#lib/form.ts';
	import { failures, perform, progress } from '#lib/git-busy.svelte.ts';
	import { pullTrunk, type Trunk } from '#lib/git.ts';
	import { hue, type Cloud, type Tile } from '#lib/projects.ts';
	import { BackgroundMark, WorkingMark } from '#lib/ui/spinners.ts';
	import ProjectIcon from '#lib/shell/ProjectIcon.svelte';
	import Caret from '#lib/ui/Caret.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import Popover from '#lib/ui/Popover.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import type { Snippet } from 'svelte';
	import ArrowDown from '~icons/ph/arrow-down';
	import ArrowDownBold from '~icons/ph/arrow-down-bold';
	import CloudBold from '~icons/ph/cloud-bold';
	import CloudFill from '~icons/ph/cloud-fill';

	type Props = {
		project: Project;
		label: string;
		labels: Map<string, string>;
		tiles: Tile[];
		epics: Epic[];
		root: boolean;
		working?: boolean;
		background?: boolean;
		needs?: number;
		trunk?: Trunk;
		focused?: string;
		/** Names the Project beside its icon and nests its rows, then each worktree with its own rows, as the expanded rail does. */
		wide?: boolean;
		/** Whether a wide row shows what it nests. */
		shown?: boolean;
		/** Owners with nested rows, counting only Tabs when a Run can stand alone. */
		owned?: Map<string, number>;
		onfold?(shown: boolean): void;
		/** Renders the rows a Project or worktree owns. */
		children?: Snippet<[string]>;
		tabList?: Snippet<[string, () => void]>;
		onfocus(id: string): void;
		onclose(id: string): void;
		ondelete(id: string): void;
		onsetup(id: string): void;
		onworktree(project: Project): void;
		onmenu(id: string): void;
		onicon(project: Project): void;
	};

	let { project, label, labels, tiles, epics, root, working = false, background = false, needs = 0, trunk, focused, wide = false, shown = true, owned = new Map(), onfold, children, tabList, onfocus, onclose, ondelete, onsetup, onworktree, onmenu, onicon }: Props =
		$props();

	const runs = $derived(epics.filter((epic) => epic.run && !epic.archived));
	const active = $derived(project.id === focused || tiles.some((tile) => tile.id === focused));
	const listed = $derived(tiles.length > 0 && active);
	const count = $derived([...owned.values()].reduce((sum, rows) => sum + rows, 0));
	const folds = $derived(wide && (owned.size > 0 || tiles.length > 0));
	const phone = $derived(form() === 'phone');
	const tint = $derived(hue(project.path));
	const pulling = $derived(progress[project.id]?.action === 'trunk');
	const failed = $derived(failures[project.id]?.action === 'trunk' ? failures[project.id].text : undefined);

	function look({ setup, state, inSync }: Cloud): { text?: string; tile?: 'lost' | 'failed'; hollow?: boolean; spinning?: boolean } {
		if (state === 'gone' || state === 'unreachable') return { text: state, tile: 'lost', hollow: true };
		if (setup === 'failed') return { text: 'setup failed', tile: 'failed' };
		if (setup !== 'ready') return { text: 'setting up', spinning: true };
		if (!inSync) return { text: 'out of sync' };
		if (state === 'asleep') return { text: 'asleep', hollow: true };
		return {};
	}

	function named<T>(heading: string, items: T[]) {
		return phone ? [{ heading, items }] : items;
	}

	let anchor = $state<HTMLElement>();
	let browsing = $state(false);
	let outside = false;

	function dismiss() {
		browsing = false;
	}

	function select(event: MouseEvent & { currentTarget: HTMLElement }, id: string) {
		// A long-press opens the menu on a timer, and its release still clicks.
		if (event.currentTarget.dataset.state === 'open') return;
		if (!wide && tabList && id === focused) {
			outside = false;
			anchor = event.currentTarget;
			browsing = true;
		} else onfocus(id);
	}

	function key(event: KeyboardEvent) {
		if (!folds || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight')) return;
		event.preventDefault();
		onfold?.(event.key === 'ArrowRight');
	}
</script>

{#snippet resolved()}
	{#each runs as epic (epic.slug)}
		{@const tally = counts(epic)}
		<span class="progress" title="Run {epic.slug}: {tally.merged + tally.skipped} of {epic.tickets.length} resolved">
			{tally.merged + tally.skipped}/{epic.tickets.length}
		</span>
	{/each}
{/snippet}

{#snippet worktree(tile: Tile)}
	{@const name = labels.get(tile.id) ?? tile.mark}
	{@const cloud = tile.cloud && look(tile.cloud)}
	{@const description = [name, cloud && 'on a Cloud Host', cloud?.text, tile.status].filter(Boolean).join(', ')}
	<Menu
		context
		items={named(name, [
			...(tile.cloud?.setup === 'failed' ? [{ label: 'Run Cloud Setup again', onselect: () => onsetup(tile.id) }] : []),
			{ label: 'Delete worktree', onselect: () => ondelete(tile.id) }
		])}
	>
		{#snippet trigger(props)}
			<button
				{...props}
				tabindex={0}
				class="worktree"
				class:focused={tile.id === focused}
				aria-label={description}
				aria-current={tile.id === focused}
				aria-haspopup={!wide && tile.id === focused ? 'dialog' : undefined}
				title={cloud ? description : tile.status ? `${name} ${tile.status}` : name}
				onclick={(event) => select(event, tile.id)}
			>
				<span class="tile squircle {cloud?.tile ?? tile.status ?? ''}">
					<span class="mark">{tile.mark}</span>
					{#if cloud}<span class="cloud" class:hollow={cloud.hollow}>{#if cloud.hollow}<CloudBold />{:else}<CloudFill />{/if}</span>{/if}
					{#if tile.needs}<span class="attention" title="{tile.needs} {tile.needs === 1 ? 'needs' : 'need'} attention"><span class="assistive">{tile.needs}</span></span>{/if}
					{#if cloud?.spinning}<span class="spinner" title="setting up"><WorkingMark /></span>{:else if tile.status === 'working'}<span class="spinner" title="working"><WorkingMark /></span>{:else if tile.status === 'background'}<span class="shell" title="background"><BackgroundMark /></span>{/if}
				</span>
				{#if wide}<span class="name">{name}{#if cloud?.text}<span class="state">{' · '}{cloud.text}</span>{/if}</span>{/if}
			</button>
		{/snippet}
	</Menu>
{/snippet}

<li class:wide class:counted={tiles.length > 0} data-flip={wide ? `project:${project.id}` : undefined} data-sort-id={project.id} data-sort-label={label}>
	<div class="head" class:parent={active && project.id !== focused}>
		<Menu context items={named(label, [
			{ label: 'Change project icon…', onselect: () => onicon(project) },
			...(trunk
				? [{ label: `Pull ${trunk.branch}`, icon: ArrowDown, hint: `${trunk.behind} new`, disabled: !!progress[project.id], onselect: () => perform(project.id, 'trunk', () => pullTrunk(project.id)) }]
				: []),
			...(root && !project.host ? [{ label: 'New worktree…', onselect: () => onworktree(project) }] : []),
			{ label: 'Close', onselect: () => onclose(project.id) }
		])} onopen={() => onmenu(project.id)}>
			{#snippet trigger(props)}
				<button
					{...props}
					tabindex={0}
					class="project"
					class:squircle={!wide}
					class:focused={project.id === focused}
					style:--hue="var(--ansi-{tint})"
					aria-label={label}
					aria-current={project.id === focused}
					aria-haspopup={!wide && project.id === focused ? 'dialog' : undefined}
					title={`${label}\n${project.path}`}
					data-project={project.id}
					onclick={(event) => select(event, project.id)}
					onkeydown={key}
				>
					<span class="square squircle">
						<ProjectIcon {project} />
						{#if needs}<span class="attention" title="{needs} {needs === 1 ? 'needs' : 'need'} attention"><span class="assistive">{needs}</span></span>{/if}
						{#if trunk}<span class="behind" class:pulling class:failed title={failed ?? `${trunk.behind} new on origin/${trunk.branch}`}><ArrowDownBold /></span>{/if}
						{#if tiles.length}<span class="count" title="{tiles.length} {tiles.length === 1 ? 'worktree' : 'worktrees'}">{tiles.length}</span>{/if}
						{#if working}<span class="spinner" title="working"><WorkingMark /></span>{:else if background}<span class="shell" title="background"><BackgroundMark /></span>{/if}
					</span>
					{#if wide}<span class="name">{label}</span>{/if}
				</button>
			{/snippet}
		</Menu>
		{#if folds}
			{#if !shown}{@render resolved()}{/if}
			{#if !shown && count}<span class="tally" title="{count} hidden">{count}</span>{/if}
			<IconButton label="{shown ? 'Collapse' : 'Expand'} {label}" aria-expanded={shown} onclick={() => onfold?.(!shown)} onkeydown={key}><Caret /></IconButton>
		{/if}
	</div>
	{#if wide}
		<div class="nested" class:shut={!shown}>
			{#if owned.has(project.id)}{@render children?.(project.id)}{/if}
			{#if tiles.length}
				<div class="branches" role="group" aria-label="Worktrees of {label}">
					{#each tiles as tile (tile.id)}
						<div class="branch" data-flip="worktree:{tile.id}">
							{@render worktree(tile)}
							{#if owned.has(tile.id)}<div class="leaves">{@render children?.(tile.id)}</div>{/if}
						</div>
					{/each}
				</div>
			{/if}
		</div>
	{:else}
		<div class="unit" class:boxed={listed}>
			{#if tiles.length}
				<div class="worktrees" class:shut={!listed} role="group" aria-label="Worktrees of {label}">
					{#each tiles as tile (tile.id)}{@render worktree(tile)}{/each}
				</div>
			{/if}
			{@render resolved()}
		</div>
	{/if}
	{#if tabList && anchor && !wide}
		<Popover bind:open={browsing} {anchor} label="Tabs in {label}" side="right" align="start" width="calc(var(--measure) / 2)"
			oninteractoutside={() => (outside = true)}
			oncloseautofocus={(event) => {
				event.preventDefault();
				if (!outside && (document.activeElement === document.body || document.activeElement?.closest('[role="dialog"]'))) anchor?.focus();
				anchor = undefined;
			}}>
			{#each [project.id, ...tiles.map((tile) => tile.id)] as owner (owner)}
				{@const name = labels.get(owner) ?? label}
				{#if owner === focused}
					<ListLabel>{name}</ListLabel>
				{:else}
					<ListItem element="button" onclick={() => { dismiss(); onfocus(owner); }}><span class="name">{name}</span></ListItem>
				{/if}
				{@render tabList(owner, dismiss)}
			{/each}
		</Popover>
	{/if}
</li>

<style>
	li {
		--square: var(--tile);
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
		border-radius: calc(var(--radius-tile) + var(--space-1));
		interpolate-size: allow-keywords;
		transition:
			margin var(--dur-med) var(--ease-out),
			padding var(--dur-med) var(--ease-out),
			background var(--dur-fast),
			box-shadow var(--dur-fast);
	}

	/* Lays its worktrees and Run progress out as the Project's own children until it boxes them. */
	.unit,
	.head {
		display: contents;
	}

	.wide {
		container-type: inline-size;
		position: relative;
		gap: 0;
		contain: layout style;
	}

	.wide .head {
		display: flex;
		align-items: center;
		gap: var(--space-1);
	}

	/* Sits clear of the count badge on the Project's corner, tied to the Project by a stem. */
	.boxed {
		--drop: calc(var(--space-3) + var(--space-1));
		position: relative;
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: var(--space-1);
		margin-top: var(--space-3);
		padding: calc((var(--square) - var(--target-min)) / 2) 0;
		border-radius: var(--radius-tile);
		background: var(--color-bg);
		box-shadow: inset 0 0 0 var(--border-width) var(--border-strong);
	}

	.boxed::before {
		content: '';
		position: absolute;
		bottom: 100%;
		left: calc(50% - var(--border-width) / 2);
		height: var(--drop);
		border-left: var(--border-width) solid var(--border-strong);
	}

	.project {
		position: relative;
		display: flex;
		align-items: center;
		box-sizing: border-box;
		width: var(--square);
		height: var(--square);
		min-width: 0;
		min-height: 0;
		padding: 0;
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-tile);
		background: var(--surface-1);
		color: var(--muted-fg);
		font: inherit;
		cursor: pointer;
	}

	.project:hover {
		background: var(--hover);
		color: var(--color-fg);
	}

	.project:not(.focused):hover :global(.monogram) {
		background: var(--hover);
	}

	.project:hover :is(.attention, .behind, .count, .spinner, .shell) {
		box-shadow: 0 0 0 calc(2 * var(--border-width)) var(--hover);
	}

	.tile::before {
		content: '';
		position: absolute;
		top: 22%;
		bottom: 22%;
		left: calc(-1 * var(--space-4) - (var(--square) - var(--target-min)) / 2);
		width: 4px;
		border-radius: 0 4px 4px 0;
		background: var(--color-fg);
		opacity: 0;
		scale: 1 0;
		transition:
			opacity var(--dur-fast),
			scale var(--dur-med) var(--ease-out);
	}

	.worktree.focused .tile::before {
		opacity: 1;
		scale: 1;
	}

	.project.focused {
		--tile-base: var(--accent);
		--tile-ink: var(--color-bg);
		--badge-ring: var(--canvas);
		border-color: var(--border-strong);
		background: none;
		color: var(--color-fg);
	}

	.project::before {
		content: '';
		position: absolute;
		top: 22%;
		bottom: 22%;
		left: calc(-1 * var(--space-4) - var(--border-width));
		width: 4px;
		border-radius: 0 4px 4px 0;
		background: var(--color-fg);
		opacity: 0;
		scale: 1 0;
		transition:
			opacity var(--dur-fast),
			scale var(--dur-med) var(--ease-out);
	}

	.project.focused::before {
		opacity: 1;
		scale: 1;
	}

	.project:focus-visible,
	.worktree:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	.square {
		--icon-pad: calc(var(--space-1) + 2 * var(--border-width));
		position: relative;
		display: grid;
		flex: none;
		place-items: center;
		width: calc(var(--square) - 2 * var(--border-width));
		height: calc(var(--square) - 2 * var(--border-width));
		border-radius: calc(var(--radius-tile) - var(--border-width));
		font-weight: 600;
	}

	@supports (corner-shape: squircle) {
		.project,
		.square {
			border-radius: calc(var(--square) * 0.42);
		}

		.tile {
			border-radius: 40%;
		}
	}

	.attention,
	.behind,
	.count,
	.cloud,
	.spinner,
	.shell {
		position: absolute;
		display: grid;
		place-items: center;
		box-sizing: border-box;
		min-width: 1.35em;
		height: 1.35em;
		border: none;
		border-radius: var(--radius-pill);
		box-shadow: 0 0 0 calc(2 * var(--border-width)) var(--badge-ring, var(--canvas));
		background: var(--surface-1);
		font-size: calc(var(--font-size-sm) - 2px);
	}

	.attention,
	.count {
		padding: 0 0.3em;
		font-variant-numeric: tabular-nums;
		font-weight: 600;
		line-height: 1;
	}

	.attention {
		top: calc(-1 * var(--space-1));
		right: calc(-1 * var(--space-1));
		min-width: 0;
		width: calc(var(--space-2) + 2 * var(--border-width));
		height: calc(var(--space-2) + 2 * var(--border-width));
		padding: 0;
		background: var(--status-waiting);
	}

	.assistive {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
	}

	.behind {
		top: calc(-1 * var(--space-1) - var(--border-width));
		left: calc(-1 * var(--space-1) - var(--border-width));
		overflow: hidden;
		color: var(--muted-fg);
	}

	.behind.pulling {
		color: var(--accent);
	}

	.pulling :global(svg) {
		animation: drop 0.9s var(--ease-out) var(--pulse);
	}

	.behind.failed {
		color: var(--git-deleted);
	}

	@keyframes drop {
		from {
			opacity: 0;
			translate: 0 -60%;
		}
		35%,
		70% {
			opacity: 1;
		}
		to {
			opacity: 0;
			translate: 0 60%;
		}
	}

	.count {
		z-index: 1;
		bottom: calc(-1 * var(--space-1) - var(--border-width));
		left: calc(-1 * var(--space-1) - var(--border-width));
		border: var(--border-width) solid var(--border);
		color: var(--muted-fg);
	}

	li.counted {
		margin-bottom: var(--space-1);
	}

	.cloud {
		bottom: calc(-1 * var(--space-1) - var(--border-width));
		left: calc(-1 * var(--space-1) - var(--border-width));
		color: var(--color-fg);
		transition: color var(--dur-fast);
	}

	.cloud.hollow {
		color: var(--muted-fg);
	}

	.spinner,
	.shell {
		right: calc(-1 * var(--space-1) - var(--border-width));
		bottom: calc(-1 * var(--space-1) - var(--border-width));
	}

	.spinner {
		color: var(--status-working);
	}

	.shell {
		color: var(--status-background);
	}

	.progress {
		align-self: center;
		color: var(--status-done);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
		line-height: 1;
	}

	.worktrees {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-height: 0;
		align-items: center;
		clip-path: inset(calc(-1 * var(--space-1) - var(--border-width)) -100vmax);
		transition:
			height var(--dur-med) var(--ease-out),
			margin var(--dur-med) var(--ease-out),
			padding var(--dur-med) var(--ease-out),
			opacity var(--dur-med),
			visibility var(--dur-med);
	}

	.worktrees.shut {
		height: 0;
		margin-top: calc(-1 * var(--space-1));
		opacity: 0;
		visibility: hidden;
	}

	.worktree {
		position: relative;
		display: flex;
		flex: none;
		align-items: center;
		box-sizing: border-box;
		width: var(--target-min);
		min-height: var(--target-min);
		padding: 0;
		border: none;
		border-radius: var(--radius-md);
		background: none;
		color: var(--color-fg);
		font: inherit;
		cursor: pointer;
	}

	.tile {
		position: relative;
		display: grid;
		flex: none;
		place-items: center;
		box-sizing: border-box;
		width: var(--target-min);
		height: var(--target-min);
		border: var(--border-width) solid var(--muted-fg);
		border-radius: calc(var(--radius-tile) - 2px);
		background: var(--surface-1);
		font-size: var(--font-size-sm);
		font-weight: 700;
	}

	.worktree:hover .tile {
		background: var(--hover);
	}

	.worktree.focused .tile {
		border-color: currentColor;
		background: var(--surface-3);
	}

	.tile.working,
	.tile.waiting,
	.tile.background,
	.tile.done {
		border-width: 2px;
		border-color: currentColor;
	}

	.tile.working {
		color: var(--status-working);
	}

	.tile.waiting {
		color: var(--status-waiting);
	}

	.tile.background {
		color: var(--status-background);
	}

	.tile.done {
		color: var(--status-done);
	}

	.tile .attention,
	.tile .cloud,
	.tile .spinner,
	.tile .shell {
		font-size: 8px;
	}

	.tile.failed {
		border-width: 2px;
		border-color: currentColor;
		color: var(--ansi-1);
	}

	.tile.stopping,
	.tile.lost {
		border-style: dashed;
		color: var(--muted-fg);
	}

	.wide .project {
		--badge-ring: var(--canvas);
		flex: 1;
		gap: var(--space-3);
		width: auto;
		height: auto;
		border: none;
		background: none;
		color: var(--color-fg);
		text-align: start;
	}

	.parent .name {
		color: color-mix(in oklab, var(--accent) 50%, var(--color-fg));
	}

	.wide .worktree.focused {
		anchor-name: --rail-end, --rail-focus;
		color: var(--accent);
	}

	.wide .worktree.focused .tile {
		background: var(--accent);
	}

	.wide .worktree.focused .mark {
		color: var(--color-bg);
	}

	.wide .project:not(.focused):hover {
		background: var(--hover);
	}

	.wide .project:hover :is(.attention, .behind, .count, .spinner, .shell) {
		box-shadow: 0 0 0 calc(2 * var(--border-width)) var(--hover);
	}

	.wide .square {
		box-sizing: border-box;
		width: var(--square);
		height: var(--square);
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-tile);
		background: var(--surface-1);
		color: var(--muted-fg);
	}

	.wide .project:hover .square {
		color: var(--color-fg);
	}

	.wide .project.focused .square {
		border-color: var(--accent);
		box-shadow: 0 0 0 var(--border-width) var(--accent);
		color: var(--color-fg);
	}

	.wide .project.focused .square:has(:global(.monogram)) {
		background: var(--accent);
	}

	@supports (corner-shape: squircle) {
		.wide .project {
			border-radius: var(--radius-tile);
		}

		.wide .square {
			border-radius: calc(var(--square) * 0.42);
		}
	}

	.name {
		min-width: 0;
		overflow: hidden;
		font-weight: 500;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.focused .name {
		color: color-mix(in oklab, var(--accent) 80%, var(--color-fg));
		font-weight: 600;
	}

	.tally {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
	}

	.wide .project::before,
	.wide .tile::before {
		display: none;
	}

	.nested,
	.branches,
	.branch {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
	}

	.nested {
		min-height: 0;
		margin-top: var(--space-1);
		clip-path: inset(calc(-1 * var(--space-1)) -100vmax);
		transition:
			height var(--dur-med) var(--ease-out),
			margin var(--dur-med) var(--ease-out),
			opacity var(--dur-med),
			visibility var(--dur-med);
	}

	.nested,
	.leaves {
		--center: calc(var(--square) / 2);
		--indent: calc(var(--center) + var(--space-3));
		position: relative;
		anchor-scope: --rail-end, --rail-focus;
		padding-left: var(--indent);
	}

	.counted .nested {
		--indent: calc(var(--square) + var(--space-3));
	}

	.leaves {
		--center: calc(var(--target-min) / 2);
		--indent: calc(var(--target-min) + var(--space-2));
	}

	.nested:not(:empty)::before,
	.leaves::before {
		content: '';
		position: absolute;
		top: 0;
		bottom: var(--space-2);
		bottom: calc(anchor(--rail-end center, 0%) + var(--radius-md));
		left: calc(var(--center) - var(--border-width) / 2);
		border-left: var(--border-width) solid var(--border-strong);
	}

	@supports (anchor-scope: --rail-focus) {
		.nested:has(.worktree.focused, > :global(ul > .shown))::after,
		.leaves:has(:global(.shown))::after {
			content: '';
			position: absolute;
			top: 0;
			bottom: anchor(--rail-focus center);
			left: calc(var(--center) - var(--border-width));
			width: calc(var(--indent) - var(--center) - var(--space-1));
			border: solid color-mix(in oklab, var(--accent) 80%, var(--border));
			border-width: 0 0 calc(2 * var(--border-width)) calc(2 * var(--border-width));
			border-bottom-left-radius: var(--radius-md);
			pointer-events: none;
		}
	}

	.wide .worktree {
		anchor-name: --rail-end;
		gap: var(--space-2);
		width: 100%;
		padding-right: var(--space-2);
		text-align: start;
	}

	.wide .worktree:not(.focused):hover {
		background: var(--hover);
	}

	.state {
		color: var(--muted-fg);
		font-weight: 400;
	}

	@container (width < 15em) {
		.counted .nested,
		.leaves {
			--indent: calc(var(--center) + var(--space-3));
		}
	}

	.nested.shut {
		height: 0;
		margin-top: 0;
		opacity: 0;
		visibility: hidden;
	}
</style>
