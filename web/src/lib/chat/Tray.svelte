<script lang="ts">
	import { color, latest, progress, same, subagents as flatten, type Placed } from '#lib/chat/agents.ts';
	import Compute from '#lib/chat/Compute.svelte';
	import Shells from '#lib/chat/Shells.svelte';
	import { commands, type Shell as Tracked } from '#lib/chat/shells.ts';
	import SubagentDot from '#lib/chat/SubagentDot.svelte';
	import SubagentRow from '#lib/chat/SubagentRow.svelte';
	import SubagentSheet from '#lib/chat/SubagentSheet.svelte';
	import type { ComputeJob, Item, Todo } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import Chip from '#lib/ui/Chip.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import { untrack } from 'svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import ArrowClockwise from '~icons/ph/arrow-clockwise';
	import CheckCircle from '~icons/ph/check-circle';
	import GitBranch from '~icons/ph/git-branch';

	const DELAY = 1500;
	const LINGER = 1000;
	const DOTS = 3;

	let { items, subagents: precomputedSubagents, allCommands, todos = [], compute = [], changes = 0, branch, newer, onrestart, onchanges, oncancel, onresolve, onopen, onattend }: { items: Item[]; subagents?: Placed[]; allCommands?: Tracked[]; todos?: Todo[]; compute?: ComputeJob[]; changes?: number; branch?: string; newer?: string; onrestart?(): void; onchanges?(): void; oncancel?(job: string): void; onresolve?(job: string): void; onopen(path: string[]): void; onattend(subagent: string): void } = $props();
	const completed = $derived(todos.length > 0 && todos.every((todo) => todo.status === 'done'));

	const all = $derived(allCommands ?? commands(items));
	const times = new SvelteMap<string, { since: number; until?: number }>();
	let now = $state(Date.now());

	$effect(() => {
		const seen = new Set<string>();
		for (const { id, item } of all) {
			seen.add(id);
			const time = untrack(() => times.get(id));
			if (item.status === 'running' && (!time || time.until !== undefined)) {
				const current = Date.now();
				times.set(id, { since: Math.min(item.startedAt ?? current, current) });
			} else if (item.status !== 'running' && time && !time.until) {
				times.set(id, { ...time, until: Date.now() });
			}
		}
		for (const [id, time] of untrack(() => [...times.entries()])) {
			if (!seen.has(id) && time.until === undefined) times.set(id, { ...time, until: Date.now() });
		}
	});

	const shells = $derived(all.filter(({ id }) => {
		const time = times.get(id);
		return !!time && (time.until ?? now) - time.since >= DELAY && now - (time.until ?? now) < LINGER;
	}));
	const ticking = $derived([...times.values()].some(({ until }) => until === undefined || now - until < LINGER));

	$effect(() => {
		if (!ticking) return;
		const timer = setInterval(() => (now = Date.now()), 100);
		return () => clearInterval(timer);
	});

	const subagents = $derived(latest(precomputedSubagents ?? flatten(items)));
	const within = (path: string[]) => subagents.some((placed) => placed.subagent.workflow && placed.path.length < path.length && same(placed.path, path.slice(0, placed.path.length)));
	const workflows = $derived(subagents.filter(({ path, subagent }) => subagent.workflow && subagent.status !== 'done' && !within(path)));
	// A Workflow's Subagents show on its own page, and a running Workflow in its own chip.
	const listed = $derived(subagents.filter((placed) => !within(placed.path) && !workflows.includes(placed)));
	const running = $derived(listed.filter(({ subagent }) => subagent.status !== 'done'));
	const finished = $derived(listed.filter(({ subagent }) => subagent.status === 'done').reverse().sort((a, b) => ended(b) - ended(a)));
	const waiting = $derived(subagents.filter(({ subagent }) => subagent.status === 'waiting'));
	const groups = $derived([{ heading: 'Running', entries: running }, { heading: 'Finished', entries: finished }].filter(({ entries }) => entries.length));
	const shown = $derived([...running, ...finished]);
	const menuGroups = $derived(groups.map(({ heading, entries }) => ({ heading, items: entries.map((entry) => ({ label: entry.subagent.task, data: entry, onselect: () => select(entry.path) })) })));
	const summary = $derived(
		[
			[running.filter(({ subagent }) => subagent.status !== 'waiting').length, 'running'],
			[finished.length, 'done']
		]
			.filter(([count]) => count)
			.map(([count, label]) => `${count} ${label}`)
			.join(', ')
	);
	const label = $derived(form() === 'phone' ? summary : summary.replace(/^(\d+)/, (count) => `${count} subagent${count === '1' ? '' : 's'}`));
	let sheet = $state(false);

	function ended({ subagent }: Placed) {
		return (subagent.startedAt ?? 0) + (subagent.totals?.durationMs ?? 0);
	}

	function select(path: string[]) {
		const subagent = subagents.find((placed) => same(placed.path, path))?.subagent;
		if (subagent?.status === 'waiting') onattend(subagent.id);
		else onopen(path);
	}
</script>

{#snippet subagentRow(data: unknown)}
	{@const { path, subagent } = data as Placed}
	<SubagentRow {subagent} color={color(items, path)} />
{/snippet}

{#snippet trigger(props: Record<string, unknown>)}
	<Chip {...props} variant="ghost" aria-label={['Subagents', summary].filter(Boolean).join(': ')}>
		<span class="dots">
			{#each shown.slice(0, DOTS) as { path, subagent } (path.join('/'))}<SubagentDot color={color(items, path)} pulse={subagent.status !== 'done'} />{/each}
		</span>
		{#if shown.length > DOTS}<span class="more">+{shown.length - DOTS}</span>{/if}
		{#if summary}<span>{label}</span>{/if}
	</Chip>
{/snippet}

{#if subagents.length || shells.length || completed || (compute.length && oncancel) || newer || (changes && onchanges)}
	<section class="tray" aria-label="Tray">
		{#if changes && onchanges}
			<Chip variant="ghost" title="Review changes" onclick={onchanges}><GitBranch aria-hidden="true" /><span>{branch ? `${branch} · ` : ''}{changes} changed {changes === 1 ? 'file' : 'files'}</span></Chip>
		{/if}
		{#if completed}
			<section aria-label="Todos">
				<Menu side="top" items={[{ heading: 'Todos', items: todos.map((todo) => ({ label: todo.text, checked: true, onselect: () => {} })) }]}>
					{#snippet trigger(props)}
						<Chip {...props} variant="ghost"><CheckCircle aria-hidden="true" /><span>{todos.length} todos done</span></Chip>
					{/snippet}
				</Menu>
			</section>
		{/if}
		{#each workflows as { path, subagent } (path.join('/'))}
			{@const name = subagent.name ?? 'Workflow'}
			{@const at = progress(subagent)}
			<Chip variant="ghost" aria-label={`Workflow ${[subagent.name, at].filter(Boolean).join(': ')}`} title={name} onclick={() => onopen(path)}>
				<SubagentDot color={color(items, path)} pulse />
				<span class="workflow">{name}</span>
				{#if at}<span class="progress">· {at}</span>{/if}
			</Chip>
		{/each}
		{#if listed.length || waiting.length}
			<section class="subagents" aria-label="Subagents">
				{#if listed.length && form() === 'phone'}
					{@render trigger({ onclick: () => (sheet = true) })}
					<SubagentSheet title="Subagents" {groups} bind:open={sheet} main={items} {onopen} {onattend} />
				{:else if listed.length}
					<Menu items={menuGroups} row={subagentRow} {trigger} side="top" />
				{/if}
				{#if waiting.length}
					<Chip variant="ghost" onclick={() => onattend(waiting[0].subagent.id)}><span class="waiting">{waiting.length} waiting</span></Chip>
				{/if}
			</section>
		{/if}
		{#if compute.length && oncancel}<Compute jobs={compute} {oncancel} {onresolve} />{/if}
		{#if shells.length}<Shells {shells} />{/if}
		{#if newer}
			<Chip variant="ghost" title="This Chat still runs the version it started with" onclick={onrestart}><ArrowClockwise aria-hidden="true" /><span>Restart to use {newer}</span></Chip>
		{/if}
	</section>
{/if}

<style>
	.tray { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); min-width: 0; margin-bottom: var(--space-2); font-size: var(--font-size-sm); }
	.subagents { display: flex; flex: none; gap: var(--space-1); }
	.dots { display: inline-flex; gap: 3px; margin-inline-end: var(--space-1); }
	.more { color: var(--muted-fg); font-variant-numeric: tabular-nums; }
	.workflow { min-width: 0; overflow: hidden; text-overflow: ellipsis; }
	.progress { flex: none; font-variant-numeric: tabular-nums; }
	.waiting { color: var(--status-waiting); }
</style>
