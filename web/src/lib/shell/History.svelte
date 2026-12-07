<script lang="ts">
	import type { Device } from '#lib/device.svelte.ts';
	import { RequestError } from '#lib/files.svelte.ts';
	import { commitFiles, letters, log, message, regroupable, reword, split, squash, undo, type Change, type Commit, type Git, type Logged, type Regroupable } from '#lib/git.ts';
	import { restoreMessage } from '#lib/shell/Changes.svelte';
	import CopyMode from '#lib/shell/CopyMode.svelte';
	import { lay, type Kind, type Rail } from '#lib/shell/graph.ts';
	import Regroup from '#lib/shell/Regroup.svelte';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Caret from '#lib/ui/Caret.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import Eyebrow from '#lib/ui/Eyebrow.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import { onMount } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import ArrowDown from '~icons/ph/arrow-down';
	import ArrowUUpLeft from '~icons/ph/arrow-u-up-left';
	import Copy from '~icons/ph/copy';
	import DotsThree from '~icons/ph/dots-three';
	import GitMerge from '~icons/ph/git-merge';
	import PencilSimple from '~icons/ph/pencil-simple';
	import Stack from '~icons/ph/stack';

	type Props = { projectId: string; repo?: string; git: Git; device: Device; onopen(change: Change, commit: Commit): void };

	let { projectId, repo, git, device, onopen }: Props = $props();

	let commits = $state.raw<Logged[]>();
	let cursor = $state<string>();
	let trunk = $state<string>();
	let base = $state<string>();
	let files = $state<Record<string, Change[]>>({});
	const expanded = new SvelteSet<string>();
	let editing = $state<{ commits: Commit[]; summary: string; description: string; loaded: boolean }>();
	let edits = 0;
	let saving = $state(false);
	let refusal = $state<string>();
	let pushed = $state(false);
	let failure = $state<string>();
	let copying = $state<string>();
	let regrouping = $state<Regroupable>();
	let refreshes = 0;
	let requested: string | undefined;
	let collapsed = $state(false);
	let pinned = $state(false);
	let anchor: HTMLElement;

	const own = $derived(commits?.filter((commit) => !commit.side) ?? []);
	const uncommitted = $derived(commits ? git.changes.length : 0);
	const rails = $derived(lay(commits ?? [], base, uncommitted > 0, !!cursor));
	const lanes = $derived(commits?.some((commit) => commit.side) ? 2 : 1);
	const trunkName = $derived(trunk?.replace(/^origin\//, ''));
	const reaches = $derived<Record<Kind, string>>({ trunk: `On ${trunk}`, pushed: trunk ? `Pushed, not on ${trunkName}` : 'Pushed', local: 'Only on this computer', wip: 'Uncommitted' });

	onMount(() => {
		refresh();
		return device.listen({
			message(message) {
				if (message.type === 'hello' || (message.type === 'git.changed' && message.projectId === projectId)) refresh();
			}
		});
	});

	async function refresh() {
		const generation = ++refreshes;
		const page = await log(projectId, undefined, repo);
		if (generation !== refreshes || (commits && page.trunk === trunk && page.base === base && page.commits.every((commit, index) => drawn(commit) === drawn(commits![index])))) return;
		({ commits, cursor, trunk, base } = page);
	}

	function drawn(commit: Logged | undefined) {
		return commit && `${commit.sha} ${commit.reach} ${commit.side} ${commit.refs}`;
	}

	/** Drops a remote branch beside its local one, whose dot already says it is pushed. */
	function labels(refs: string[]) {
		return refs.filter((name) => !(name.startsWith('origin/') && refs.includes(name.slice('origin/'.length))));
	}

	function tone(name: string) {
		if (name === git.branch && !git.detached) return 'head';
		return name === trunk || name === trunkName ? 'trunk' : undefined;
	}

	async function more() {
		const from = cursor;
		if (!from || from === requested) return;
		requested = from;
		const page = await log(projectId, from, repo);
		if (cursor !== from || !commits) return;
		commits = [...commits, ...page.commits];
		cursor = page.cursor;
	}

	function track(heading: HTMLElement) {
		const scroller = heading.parentElement!;
		const scrolled = () => {
			if (!collapsed && scroller.scrollTop + 2 * scroller.clientHeight >= scroller.scrollHeight) more();
		};
		const observer = new IntersectionObserver(([entry]) => (pinned = !entry.isIntersecting && entry.boundingClientRect.top > entry.rootBounds!.bottom), {
			root: scroller,
			// The 2px covers the heading's overlapping border and rounded height, so a heading fully in view never reads as pinned.
			rootMargin: `0px 0px ${2 - heading.offsetHeight}px`
		});
		observer.observe(anchor);
		scroller.addEventListener('scroll', scrolled, { passive: true });
		return () => {
			observer.disconnect();
			scroller.removeEventListener('scroll', scrolled);
		};
	}

	function activate() {
		if (pinned) anchor.scrollIntoView({ block: 'start' });
		else collapsed = !collapsed;
	}

	async function toggle(sha: string) {
		if (expanded.delete(sha)) return;
		expanded.add(sha);
		files[sha] ??= await commitFiles(projectId, sha, repo);
	}

	async function edit(range: Commit[]) {
		const generation = ++edits;
		editing = { commits: range, summary: '', description: '', loaded: false };
		refusal = undefined;
		pushed = false;
		try {
			const messages = await Promise.all(range.toReversed().map(({ sha }) => message(projectId, sha, repo)));
			const [summary, ...rest] = messages.join('\n\n').split('\n');
			if (generation === edits && editing) editing = { commits: range, summary, description: rest.join('\n').replace(/^\n+/, ''), loaded: true };
		} catch (error) {
			refusal = error instanceof Error ? error.message : String(error);
		}
	}

	function squashInto(commit: Logged) {
		const at = own.indexOf(commit);
		if (at > 0) edit(own.slice(0, at + 1));
	}

	async function save(event?: SubmitEvent) {
		event?.preventDefault();
		if (!editing?.loaded || !editing.summary.trim() || saving) return;
		const { commits: range, summary, description } = editing;
		const text = description.trim() ? `${summary.trim()}\n\n${description}` : summary.trim();
		saving = true;
		refusal = undefined;
		try {
			if (range.length > 1) await squash(projectId, range.at(-1)!.sha, range[0].sha, text, pushed, repo);
			else await reword(projectId, range[0].sha, text, repo);
			editing = undefined;
		} catch (error) {
			refusal = error instanceof Error ? error.message : String(error);
			pushed = error instanceof RequestError && error.status === 428;
		} finally {
			saving = false;
		}
	}

	async function regroupFrom(commit: Commit) {
		failure = undefined;
		try {
			regrouping = await regroupable(projectId, commit.sha, repo);
		} catch (error) {
			failure = error instanceof Error ? error.message : String(error);
		}
	}

	async function undoCommit() {
		failure = undefined;
		try {
			restoreMessage(projectId, await undo(projectId, repo), repo);
		} catch (error) {
			failure = error instanceof Error ? error.message : String(error);
		}
	}

	function copy(text: string) {
		navigator.clipboard.writeText(text).catch(() => (copying = text));
	}

	function key(event: KeyboardEvent & { currentTarget: HTMLElement }) {
		if (event.defaultPrevented || event.isComposing || event.ctrlKey || event.metaKey || event.altKey) return;
		const row = event.target instanceof HTMLElement ? event.target.closest<HTMLElement>('[data-sha]') : null;
		const rows = [...event.currentTarget.querySelectorAll<HTMLElement>('[data-sha]')];
		const commit = commits?.find(({ sha }) => sha === row?.dataset.sha);
		const mine = commit && !commit.side ? commit : undefined;
		const at = row ? rows.indexOf(row) : -1;
		const actions: Record<string, () => void> = {
			j: () => rows[Math.min(rows.length - 1, at + 1)]?.focus(),
			ArrowDown: () => rows[Math.min(rows.length - 1, at + 1)]?.focus(),
			k: () => rows[Math.max(0, at - 1)]?.focus(),
			ArrowUp: () => rows[Math.max(0, at - 1)]?.focus(),
			r: () => mine && edit([mine]),
			q: () => mine && squashInto(mine),
			g: () => mine && own.indexOf(mine) > 0 && regroupFrom(mine),
			y: () => commit && copy(commit.short),
			Y: () => commit && copy(commit.sha),
			z: undoCommit
		};
		const action = actions[event.key];
		if (!action) return;
		event.preventDefault();
		action();
	}
</script>

{#snippet rail({ lane, kind, edges, join }: Rail)}
	<span class="rail" title={reaches[kind]} aria-hidden="true">
		{#each edges.slice(0, lanes) as [up, down], at}
			{#if up}<span class={['edge', 'up', up]} style:--lane={at}></span>{/if}
			{#if down}<span class={['edge', 'down', down]} style:--lane={at}></span>{/if}
		{/each}
		{#if join}<svg class="join" viewBox="0 0 1 1" preserveAspectRatio="none"><path d="M1 0C1 .8 0 .4 0 1" vector-effect="non-scaling-stroke" /></svg>{/if}
		<span class={['node', kind]} style:--lane={lane}></span>
	</span>
{/snippet}

{#snippet through({ edges }: Rail)}
	<span class="rail" aria-hidden="true">
		{#each edges.slice(0, lanes) as [, down], at}
			{#if down}<span class={['edge', down]} style:--lane={at}></span>{/if}
		{/each}
	</span>
{/snippet}

<span class="anchor" bind:this={anchor}></span>
<div class="row heading" class:pinned {@attach track}>
	<button class="entry" aria-expanded={!collapsed} title={pinned ? 'Jump to History' : undefined} onclick={activate}>
		<Caret />
		<span class="title"><Eyebrow>History</Eyebrow></span>
		{#if pinned}<span class="jump">Jump<ArrowDown /></span>{/if}
	</button>
</div>
{#if !collapsed}
	{#if failure}<p class="failure" role="alert">{failure}</p>{/if}
	<!-- svelte-ignore a11y_no_static_element_interactions (Keys act on the focused commit.) -->
	<div class="list" style:--lanes={lanes} onkeydown={key}>
		{#if commits?.length}
			<p class="legend">
				{#if trunk}<span><span class="node trunk"></span>on {trunkName}</span>{/if}
				<span><span class="node pushed"></span>pushed</span>
				<span><span class="node local"></span>local only</span>
			</p>
		{/if}
		<ul aria-label="Commits">
			{#if uncommitted}
				<li class="item">
					{@render rail(rails[0])}
					<div class="row uncommitted">
						<span class="text"><span class="subject">Uncommitted changes</span><span class="meta">{uncommitted} {uncommitted === 1 ? 'file' : 'files'}</span></span>
					</div>
				</li>
			{/if}
			{#each commits ?? [] as commit, index (commit.sha)}
				{@const open = expanded.has(commit.sha)}
				{@const mine = own.indexOf(commit)}
				{@const drawing = rails[index + (uncommitted ? 1 : 0)]}
				{@const items = [
					...(mine >= 0 ? [{ label: 'Edit Message…', icon: PencilSimple, shortcut: 'r', onselect: () => edit([commit]) }] : []),
					...(mine > 0 ? [{ label: 'Squash Newer Commits Into This…', icon: GitMerge, shortcut: 'q', onselect: () => squashInto(commit) }] : []),
					...(mine > 0 ? [{ label: 'Regroup From Here…', icon: Stack, shortcut: 'g', onselect: () => regroupFrom(commit) }] : []),
					{ label: 'Copy Short Hash', icon: Copy, shortcut: 'y', onselect: () => copy(commit.short) },
					{ label: 'Copy Full Hash', icon: Copy, shortcut: 'Y', onselect: () => copy(commit.sha) },
					...(mine === 0 ? [{ label: 'Undo Last Commit', icon: ArrowUUpLeft, shortcut: 'z', onselect: undoCommit }] : [])
				]}
				<li class="item">
					{@render rail(drawing)}
					<div class="row">
						<Menu context {items}>
							{#snippet trigger(props)}
								<button
									{...props}
									class="commit"
									data-sha={commit.sha}
									aria-expanded={open}
									title={`${commit.subject}\n${reaches[commit.reach]}`}
									onclick={(event) => {
										if (event.currentTarget.dataset.state !== 'open') toggle(commit.sha);
									}}
								>
									<Caret />
									<span class="text">
										<span class="line">
											<span class="subject">{commit.subject}</span>
											{#if commit.refs}
												<span class="refs">
													{#each labels(commit.refs) as name (name)}
														{@const kind = tone(name)}
														<span class={['ref', kind]}><Badge tone={kind ? 'soft' : 'outline'} small>{name}</Badge></span>
													{/each}
												</span>
											{/if}
										</span>
										<span class="meta"><span class="sha">{commit.short}</span> · {commit.author} · {commit.date}</span>
									</span>
								</button>
							{/snippet}
						</Menu>
						<Menu {items}>
							{#snippet trigger(props)}
								<IconButton {...props} label={`Actions for ${commit.short}`}><DotsThree /></IconButton>
							{/snippet}
						</Menu>
					</div>
					{#if open && files[commit.sha]}
						{@render through(drawing)}
						<ul aria-label="Files in {commit.short}">
							{#each files[commit.sha] as change (change.path)}
								{@const { name, dir } = split(change.path)}
								<li>
									<button
										class="file"
										class:deleted={change.kind === 'deleted'}
										style:--git="var(--git-{change.kind})"
										title={change.from ? `${change.from} → ${change.path}` : change.path}
										onclick={() => onopen(change, commit)}
									>
										<span class="letter" aria-hidden="true">{letters[change.kind]}</span>
										<span class="name">{name}</span>
										<span class="dir">{dir}</span>
									</button>
								</li>
							{:else}
								<li class="empty">No files changed</li>
							{/each}
						</ul>
					{/if}
				</li>
			{/each}
		</ul>
		{#if commits?.length === 0}<p>No commits</p>{/if}
	</div>
{/if}

<CopyMode bind:text={copying} />

{#if regrouping}<Regroup {projectId} {repo} data={regrouping} onclose={() => (regrouping = undefined)} />{/if}

<Dialog
	bind:open={() => !!editing, (open) => !open && (editing = undefined)}
	title={editing && editing.commits.length > 1 ? `Squash ${editing.commits.length} commits` : 'Edit commit message'}
	description={editing
		? editing.commits.length > 1
			? `${editing.commits.at(-1)!.short} and ${editing.commits.length === 2 ? 'the newer commit' : `${editing.commits.length - 1} newer commits`} become one`
			: `${editing.commits[0].short} · ${editing.commits[0].subject}`
		: ''}
>
	{#if editing}
		<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Ctrl+Enter saves from either field.) -->
		<form
			id="reword"
			onsubmit={save}
			onkeydown={(event) => {
				if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) save();
			}}
		>
			<TextField
				bind:value={editing.summary}
				aria-label="Summary"
				placeholder="Summary"
				spellcheck="true"
				autocomplete="off"
				enterkeyhint="next"
				disabled={!editing.loaded || saving}
				onkeydown={(event) => {
					if (event.key !== 'Enter' || event.ctrlKey || event.metaKey) return;
					event.preventDefault();
					event.currentTarget.form?.querySelector('textarea')?.focus();
				}}
			/>
			<TextArea
				bind:value={editing.description}
				aria-label="Description"
				placeholder="Description"
				rows={8}
				spellcheck="true"
				disabled={!editing.loaded || saving}
			/>
			{#if refusal}<p role="alert">{refusal}</p>{/if}
		</form>
	{/if}
	{#snippet actions()}
		<Button disabled={saving} onclick={() => (editing = undefined)}>Cancel</Button>
		<Button type="submit" form="reword" variant={pushed ? 'danger' : 'primary'} disabled={saving || !editing?.loaded || !editing.summary.trim()}>
			{saving ? 'Saving…' : pushed ? 'Squash Anyway' : editing && editing.commits.length > 1 ? 'Squash' : 'Save'}
		</Button>
	{/snippet}
</Dialog>

<style>
	.anchor {
		display: block;
	}

	.heading {
		position: sticky;
		top: 0;
		bottom: 0;
		z-index: 2;
		border-top: var(--border-width) solid var(--border);
		background: var(--chrome);
	}

	.pinned {
		box-shadow: 0 -6px 12px -8px color-mix(in oklab, var(--ansi-0) 45%, transparent);
	}

	.entry {
		flex: 1;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
		padding: 0 var(--space-2);
	}

	.title {
		flex: 1;
	}

	.jump {
		display: inline-flex;
		flex: none;
		align-items: center;
		gap: var(--space-1);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.list {
		padding: 0 var(--space-2) var(--space-3);
	}

	.item {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
	}

	.item > ul {
		grid-column: 2;
	}

	.rail {
		position: relative;
		width: calc(var(--lanes) * var(--space-4));
	}

	.trunk {
		--reach: var(--status-done);
	}

	.pushed,
	.head {
		--reach: var(--accent);
	}

	.local,
	.uncommitted,
	.wip {
		--reach: var(--git-modified);
	}

	.edge {
		position: absolute;
		top: 0;
		bottom: 0;
		left: calc(var(--space-2) + var(--lane) * var(--space-4));
		border-left: calc(2 * var(--border-width)) solid var(--reach);
		translate: calc(-1 * var(--border-width)) 0;
	}

	.edge:is(.local, .wip) {
		border-left-style: dashed;
	}

	.up {
		bottom: 50%;
	}

	.down {
		top: 50%;
	}

	.join {
		position: absolute;
		top: 0;
		left: var(--space-2);
		width: var(--space-4);
		height: 50%;
		overflow: visible;
		fill: none;
		stroke: var(--status-done);
		stroke-width: calc(2 * var(--border-width));
	}

	.node {
		display: inline-block;
		box-sizing: border-box;
		width: calc(var(--space-2) + var(--space-1));
		height: calc(var(--space-2) + var(--space-1));
		border-radius: 50%;
		background: var(--reach);
	}

	.rail .node {
		position: absolute;
		top: 50%;
		left: calc(var(--space-2) + var(--lane) * var(--space-4));
		translate: -50% -50%;
	}

	.node:is(.local, .wip) {
		border: calc(2 * var(--border-width)) solid var(--reach);
		background: var(--chrome);
	}

	.legend {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1) var(--space-3);
		padding: 0 var(--space-2) var(--space-1);
		font-size: var(--font-size-sm);
	}

	.legend > span {
		display: inline-flex;
		align-items: center;
		gap: var(--space-1);
	}

	.uncommitted {
		min-height: var(--target-min);
		padding: var(--space-2) var(--space-3) var(--space-2) calc(var(--space-2) + var(--space-1) + 1em);
	}

	.uncommitted:hover {
		background: none;
	}

	.uncommitted .subject {
		color: var(--reach);
	}

	.line {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
	}

	.line .subject {
		flex: 1 1 0;
		min-width: 2em;
	}

	.refs {
		display: flex;
		flex: 0 1 auto;
		gap: var(--space-1);
		max-width: 70%;
		overflow: hidden;
	}

	.ref {
		display: inline-flex;
		flex: none;
		color: var(--reach);
	}

	ul {
		margin: 0;
		padding: 0;
		list-style: none;
	}

	button {
		display: flex;
		gap: var(--space-2);
		width: 100%;
		min-height: var(--target-min);
		border: none;
		background: none;
		color: var(--color-fg);
		font: inherit;
		text-align: left;
		white-space: nowrap;
		cursor: pointer;
	}

	button:hover {
		background: var(--hover);
	}

	button:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-inset);
	}

	.row {
		display: flex;
		align-items: center;
	}

	.row:hover {
		background: var(--hover);
	}

	/* Shows row actions where a pointer can hover; touch keeps them visible. */
	@media (hover: none) {
		.row > :global(button:last-child:not(:first-child)) {
			opacity: 0.45;
		}
	}

	@media (hover: hover) {
		.row > :global(button:last-child:not(:first-child)) {
			opacity: 0;
			transition: opacity var(--dur-fast);
		}

		.row:hover > :global(button:last-child:not(:first-child)),
		.row:focus-within > :global(button:last-child:not(:first-child)),
		.row > :global(button[data-state='open']) {
			opacity: 1;
		}
	}

	li > .row,
	.file {
		border-radius: var(--radius-md);
	}

	.row button:hover {
		background: none;
	}

	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.failure {
		color: var(--git-deleted);
	}

	.commit {
		flex: 1;
		min-width: 0;
		align-items: center;
		gap: var(--space-1);
		padding: var(--space-2) var(--space-3) var(--space-2) var(--space-2);
	}



	.text {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-width: 0;
		line-height: 1.3;
	}

	.subject,
	.meta {
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.meta {
		color: color-mix(in oklab, var(--muted-fg) 80%, transparent);
		font-size: var(--font-size-sm);
	}

	.file {
		align-items: center;
		padding: 0 var(--space-3) 0 calc(var(--space-2) + var(--space-1) + 1em);
	}

	.letter {
		flex: none;
		width: 1ch;
		color: var(--git);
		font-size: var(--font-size-sm);
		font-weight: 700;
	}

	.deleted .name {
		text-decoration: line-through;
	}

	.name {
		flex: none;
		max-width: 70%;
		overflow: hidden;
		font-size: var(--font-size-code);
		text-overflow: ellipsis;
	}

	.dir {
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		text-overflow: ellipsis;
	}

	.empty,
	p {
		margin: 0;
		padding: var(--space-2) var(--space-3);
		color: var(--muted-fg);
	}

	.empty {
		padding-left: calc(var(--space-2) + var(--space-1) + 1em);
	}
</style>
