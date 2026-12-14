<script lang="ts" module>
	import type { Git, Trunk } from '#lib/git.ts';
	import { lazy, warmUp } from '#lib/paint.svelte.ts';

	const picker = lazy(() => import('#lib/shell/BranchPicker.svelte'));

	export type Section = 'files' | 'artifacts' | 'git' | 'compare' | 'epics';

	const sections: { id: Section; label: string }[] = [
		{ id: 'files', label: 'Files' },
		{ id: 'artifacts', label: 'Artifacts' },
		{ id: 'git', label: 'Git' },
		{ id: 'compare', label: 'Compare' },
		{ id: 'epics', label: 'Epics' }
	];

	/** `artifacts` is whether a repository holds any; a plain folder always offers the section. */
	export function available(git?: Git, host?: string, artifacts = false) {
		return sections.filter(({ id }) => id === 'files' || (id === 'artifacts' ? !host && (git?.isRepo === false || artifacts) : git?.isRepo && !(host && id === 'epics')));
	}

	export function showing(section: Section, git?: Git, host?: string, artifacts = false) {
		return available(git, host, artifacts).find(({ id }) => id === section) ?? sections[0];
	}

	const moved: Record<string, Section> = { changes: 'git', history: 'git', search: 'files' };

	export function savedSection(saved: string = 'files') {
		return moved[saved] ?? (saved as Section);
	}
</script>

<script lang="ts">
	import { edition } from '#lib/config.svelte.ts';
	import { any, touches } from '#lib/artifacts.ts';
	import type { Chat, Device, Epic, Project, SessionKey } from '#lib/device.svelte.ts';
	import type { Against, Cursor, OpenDiff, Reviewing, Selection } from '#lib/files.svelte.ts';
	import { form } from '#lib/form.ts';
	import { progress } from '#lib/git-busy.svelte.ts';
	import { sidebarPosition } from '#lib/sidebar.svelte.ts';
	import type { Change } from '#lib/git.ts';
	import type { PrReview } from '#lib/pr-reviews.ts';
	import Artifacts from '#lib/shell/Artifacts.svelte';
	import Changes from '#lib/shell/Changes.svelte';
	import Compare from '#lib/shell/Compare.svelte';
	import Epics from '#lib/shell/Epics.svelte';
	import Files from '#lib/shell/Files.svelte';
	import History from '#lib/shell/History.svelte';
	import SnapshotStatus from '#lib/shell/SnapshotStatus.svelte';
	import Chip from '#lib/ui/Chip.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import type { Snippet } from 'svelte';
	import CaretUpDown from '~icons/ph/caret-up-down';
	import GitBranch from '~icons/ph/git-branch';

	type Props = {
		open: boolean;
		/** Whether the Sidebar is on screen, which a phone's always-open one is only while its Sheet shows. */
		visible: boolean;
		activePath?: string;
		project?: Project;
		label?: string;
		git?: Git;
		trunk?: Trunk;
		device: Device;
		section: Section;
		meters?: Snippet;
		epics?: Epic[];
		comparison?: Selection | Reviewing;
		chats?: Chat[];
		reviews?: PrReview[];
		activeDiff?: OpenDiff;
		oncompare(selection?: Selection | Reviewing): void;
		onchat(chatId: string): void;
		onresume(session: SessionKey): void;
		onopen(path: string, cursor?: Cursor, write?: boolean): void;
		onrename(from: string, to: string): void;
		onartifact(path: string): void;
		onremoveartifact(path: string): void;
		ondiff(change: Change, against: Against, draft?: string, replace?: boolean): void;
		onchanges(projectId: string): void;
		onepic(slug: string): void;
		onfocus(projectId: string): void;
		toggle?: Snippet;
	};

	let {
		open,
		visible,
		activePath,
		project,
		label,
		git,
		trunk,
		device,
		section = $bindable(),
		meters,
		epics,
		comparison,
		chats = [],
		reviews,
		activeDiff,
		oncompare,
		onchat,
		onresume,
		onopen,
		onrename,
		onartifact,
		onremoveartifact,
		ondiff,
		onchanges,
		onepic,
		onfocus,
		toggle
	}: Props = $props();

	let switching = $state(false);
	let files = $state<Files>();
	const Picker = $derived(picker());
	const repository = $derived(git?.isRepo && project && !project.host ? project.id : undefined);
	let holding = $state<string>();
	let changes = $state(0);
	const artifacts = $derived(!!repository && holding === repository);
	const shown = $derived(available(git, project?.host, artifacts));
	const current = $derived(showing(section, git, project?.host, artifacts).id);
	const id = $props.id();
	let viewport = $state(window.innerWidth);
	let width = $state<number>();
	let drag = $state<{ x: number; width: number }>();
	const maximum = $derived(Math.min(640, viewport * 0.6));
	const minimum = $derived(Math.min(160, maximum));
	const size = $derived(Math.min(maximum, Math.max(minimum, width ?? (edition() === 'work' ? 232 : 280))));
	const direction = $derived(sidebarPosition.side === 'right' ? -1 : 1);

	$effect(() =>
		device.listen({
			message(message) {
				if (message.type === 'hello' || (message.type === 'fs.changed' && message.projectId === repository && message.paths.some(touches))) changes++;
			}
		})
	);

	/** Learns whether the repository holds any artifacts, once the Sidebar is on screen. */
	$effect(() => {
		const projectId = repository;
		void changes;
		if (!projectId || !visible) return;
		let live = true;
		any(projectId).then((found) => live && (holding = found ? projectId : undefined), () => {});
		return () => (live = false);
	});

	export function focusSearch() {
		files?.focusSearch();
	}

	function resize(value: number) {
		width = Math.min(maximum, Math.max(minimum, value));
	}

	function resizeKey(event: KeyboardEvent) {
		if (event.key === 'ArrowLeft') resize(size - 16 * direction);
		else if (event.key === 'ArrowRight') resize(size + 16 * direction);
		else if (event.key === 'Home') resize(minimum);
		else if (event.key === 'End') resize(maximum);
		else return;
		event.preventDefault();
	}
</script>

<svelte:window bind:innerWidth={viewport} />

<aside
	{id}
	aria-label="Sidebar"
	class:closed={!open}
	class:phone={form() === 'phone'}
	class:right={form() === 'desktop' && sidebarPosition.side === 'right'}
	class:dragging={!!drag}
	style:width={form() === 'desktop' ? `${open ? size : 0}px` : undefined}
>
	<div class="clip">
		<div class="content" style:width={form() === 'desktop' ? `${size}px` : undefined}>
			{#snippet branch()}
				{#if git?.branch && project?.worktree}
					<p class="branch" title={git.branch}><GitBranch role="img" aria-label="Branch" /><span>{git.branch}</span></p>
				{:else if git?.branch}
					<div class="switch">
						<Chip variant="ghost" title="Switch branch" aria-haspopup="dialog" aria-expanded={switching} onclick={() => ((switching = true), warmUp())}>
							<GitBranch role="img" aria-label="Branch" /><span>{git.branch}</span><CaretUpDown />
						</Chip>
					</div>
				{/if}
			{/snippet}
			{#if form() === 'desktop'}
				<header>
					{#if project}
						<h1 title={project.path}>{label}</h1>
						{@render branch()}
						{#if visible}
							{#key project.id}<SnapshotStatus projectId={project.id} {device} />{/key}
						{/if}
					{/if}
					{@render toggle?.()}
				</header>
			{/if}
			{#if project}
				{#if form() === 'phone'}{@render branch()}{/if}
				{#if git?.branch && !project.worktree}
					<Dialog bind:open={switching} full={form() === 'phone'} title="Switch branch" description="Uncommitted changes come along unless they clash with the branch.">
						{#if Picker}<Picker projectId={project.id} current={git.branch} origin={!!git.origin} onswitch={() => (switching = false)} />{/if}
					</Dialog>
				{/if}
				<div class="sections">
					<Segmented aria-label="Sections" options={shown.map(({ id, label }) => ({ value: id, label, busy: id === 'git' && current !== 'git' && !!progress[project.id] }))} bind:value={() => current, (id) => (section = id)} />
				</div>
				{#key project.id}
					<Files bind:this={files} {activePath} projectId={project.id} {device} changes={git?.changes ?? []} hidden={current !== 'files'} plain={git?.isRepo === false && !project.host} {chats} {onchat} {onopen} {onrename} {onartifact} />
				{/key}
				{#if current === 'artifacts'}
					{#key project.id}
						<Artifacts projectId={project.id} {device} visible={visible} {chats} onopen={onartifact} {onchat} {onresume} {onrename} onremove={onremoveartifact} />
					{/key}
				{:else if current === 'git'}
					{#key project.id}
						{#if git}
							<Changes projectId={project.id} name={label ?? project.path} {git} {trunk} {device} onopen={(path) => onopen(path)} {ondiff} onchanges={() => onchanges(project.id)}>
								{#snippet children(repo, shown)}<History projectId={project.id} {repo} git={shown} {device} onopen={ondiff} />{/snippet}
							</Changes>
						{/if}
					{/key}
				{:else if current === 'compare'}
					{#key project.id}
						{#if git}<Compare projectId={project.id} {git} {device} selection={comparison} {reviews} {activeDiff} onselect={oncompare} onopen={ondiff} {onfocus} />{/if}
					{/key}
				{:else if current === 'epics'}
					<Epics epics={epics ?? []} onopen={onepic} />
				{/if}
			{/if}
			{#if form() === 'desktop'}{@render meters?.()}{/if}
		</div>
	</div>
	{#if form() === 'desktop'}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focusable separators support keyboard resizing.) -->
		<div
			class="resizer"
			class:dragging={!!drag}
			role="separator"
			aria-label="Resize sidebar"
			aria-controls={id}
			aria-orientation="vertical"
			aria-valuemin={Math.round(minimum)}
			aria-valuemax={Math.round(maximum)}
			aria-valuenow={Math.round(size)}
			tabindex="0"
			onkeydown={resizeKey}
			onpointerdown={(event) => {
				if (event.button !== 0) return;
				event.preventDefault();
				drag = { x: event.clientX, width: size };
				event.currentTarget.setPointerCapture(event.pointerId);
			}}
			onpointermove={(event) => {
				if (drag && event.currentTarget.hasPointerCapture(event.pointerId)) resize(drag.width + (event.clientX - drag.x) * direction);
			}}
			onpointerup={(event) => event.currentTarget.releasePointerCapture(event.pointerId)}
			onlostpointercapture={() => (drag = undefined)}
		></div>
	{/if}
</aside>

<style>
	aside {
		position: relative;
		display: flex;
		flex: none;
		width: 280px;
		border: var(--border-width) solid var(--pane-border);
		border-radius: var(--radius-xl);
		background: var(--chrome);
		transition:
			width var(--dur-med) var(--ease-out),
			margin var(--dur-med) var(--ease-out);
	}

	.dragging {
		transition: none;
	}

	.closed {
		margin-right: calc(-1 * var(--gutter) - 2 * var(--border-width));
		visibility: hidden;
		transition:
			width var(--dur-med) var(--ease-out),
			margin var(--dur-med) var(--ease-out),
			visibility var(--dur-med);
	}

	.right.closed {
		margin-right: 0;
		margin-left: calc(-1 * var(--gutter) - 2 * var(--border-width));
	}

	.clip {
		display: flex;
		flex: 1;
		min-width: 0;
		border-radius: calc(var(--radius-xl) - var(--border-width));
		overflow: clip;
	}

	.right .clip {
		justify-content: flex-end;
	}

	.content {
		display: flex;
		flex: none;
		flex-direction: column;
		gap: var(--space-2);
		min-height: 0;
	}

	.resizer {
		position: absolute;
		z-index: 1;
		inset: var(--radius-xl) calc(-1 * var(--gutter) - var(--border-width) - 3px) var(--radius-xl) auto;
		width: calc(var(--gutter) + 6px);
		cursor: col-resize;
		touch-action: none;
		user-select: none;
	}

	.resizer::after {
		content: '';
		position: absolute;
		inset: 0 calc(50% - 1px);
		border-radius: 1px;
	}

	.resizer:hover::after,
	.resizer:focus-visible::after,
	.resizer.dragging::after {
		background: var(--border-strong);
	}

	.resizer:focus-visible {
		outline: none;
	}

	.right {
		order: 1;
	}

	.right .resizer {
		inset: var(--radius-xl) auto var(--radius-xl) calc(-1 * var(--gutter) - var(--border-width) - 3px);
	}

	.phone {
		flex: 1;
		width: auto;
		min-height: 0;
		padding-top: var(--space-2);
		border: none;
		border-radius: 0;
	}

	.phone .content {
		flex: 1;
		min-width: 0;
	}

	/* Matches a Tab's height so the title row lines up with the Tab strip beside it. */
	header {
		display: flex;
		justify-content: flex-end;
		align-items: center;
		gap: var(--space-2);
		min-height: calc(var(--target-min) + var(--space-2));
		padding: var(--space-2) var(--space-2) 0 var(--space-4);
	}

	.right header {
		flex-direction: row-reverse;
		padding: var(--space-2) var(--space-4) 0 var(--space-2);
	}

	h1 {
		flex: 1;
		min-width: 0;
		margin: 0;
		overflow: hidden;
		font-size: var(--font-size-lg);
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.branch {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		margin: 0;
		padding: 0 var(--space-4);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.branch :global(svg) {
		flex: none;
	}

	.switch {
		display: flex;
		padding: 0 var(--space-2);
	}

	header :is(.branch, .switch) {
		flex: 0 1 auto;
		min-width: 0;
		padding: 0;
	}

	.branch span,
	.switch span {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.sections {
		margin: 0 var(--space-2);
	}
</style>
