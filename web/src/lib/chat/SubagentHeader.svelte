<script lang="ts">
	import Elapsed from '#lib/chat/Elapsed.svelte';
	import { color, totals, type Placed } from '#lib/chat/agents.ts';
	import SubagentDot from '#lib/chat/SubagentDot.svelte';
	import { agentNames, logos } from '#lib/chat/sessions.ts';
	import { effortChoice } from '#lib/config.svelte.ts';
	import type { Item, Subagent } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import { SubagentMark, WaitingMark } from '#lib/ui/spinners.ts';
	import CaretLeft from '~icons/ph/caret-left';
	import CheckBold from '~icons/ph/check-bold';
	import XBold from '~icons/ph/x-bold';

	let { subagent, path, trail, main, onopen }: { subagent: Subagent; path: string[]; trail: Placed[]; main: Item[]; onopen(path: string[]): void } = $props();

	const marks = { working: SubagentMark, waiting: WaitingMark, done: CheckBold };
	const ended = $derived(subagent.outcome === 'failed' || subagent.outcome === 'stopped' ? subagent.outcome : undefined);
	const Mark = $derived(ended ? XBold : marks[subagent.status]);
</script>

<header class="header" class:phone={form() === 'phone'}>
	<nav aria-label="Breadcrumb">
		<button class="crumb" onclick={() => onopen([])}><CaretLeft />Main</button>
		{#each trail as { path, subagent: ancestor } (path.join('/'))}
			<span class="separator">/</span>
			<button class="crumb" title={ancestor.task} onclick={() => onopen(path)}><SubagentDot color={color(main, path)} />{ancestor.task}</button>
		{/each}
		<span class="separator">/</span>
		<span class="current" aria-current="page"><SubagentDot color={color(main, path)} /><strong>{subagent.task}</strong></span>
	</nav>
	{#if subagent.agent}{@const Logo = logos[subagent.agent]}<span class="logo" role="img" aria-label={agentNames[subagent.agent]} title={agentNames[subagent.agent]}><Logo aria-hidden="true" /></span>{/if}
	{#if subagent.name}<Badge tone="outline" title="Name">{subagent.name}</Badge>{/if}
	{#if subagent.role}<span class="role" title="Role">{subagent.role}</span>{/if}
	{#if subagent.model}<Badge tone="outline" title="Model">{subagent.model}</Badge>{/if}
	{#if subagent.effort}<Badge tone="outline" title="Effort">{subagent.agent ? effortChoice(subagent.agent, subagent.effort).label : subagent.effort}</Badge>{/if}
	<span class="status {subagent.status}" class:ended>
		<span class="mark" title={ended ?? subagent.status}><Mark /></span>
		{#if subagent.status !== 'done'}
			{#if subagent.startedAt}<Elapsed startedAt={subagent.startedAt} />{/if}
		{:else}
			{#if ended}<span class="outcome">{ended}</span>{/if}
			{#if ended && subagent.totals}<span>·</span>{/if}
			{#if subagent.totals}<span>{totals(subagent.totals)}</span>{/if}
		{/if}
	</span>
</header>

<style>
	.header { display: flex; flex: none; flex-wrap: wrap; align-items: center; gap: var(--space-1) var(--space-2); padding: var(--space-2) var(--space-6); border-bottom: var(--border-width) solid var(--border); font-size: var(--font-size-sm); }
	nav { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-1); min-width: 0; margin-right: var(--space-1); }
	.crumb { display: inline-flex; align-items: center; gap: var(--space-1); max-width: 14em; min-height: var(--target-min); padding: 0 var(--space-1); border: none; border-radius: var(--radius-md); background: none; color: var(--muted-fg); font: inherit; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; cursor: pointer; }
	.crumb:hover { background: var(--hover); color: var(--color-fg); }
	.separator { color: var(--muted-fg); }
	.current { display: inline-flex; align-items: center; gap: var(--space-1); min-width: 0; }
	.current :global(svg) { flex: none; }
	.current strong { min-width: 0; overflow-wrap: anywhere; }
	.logo { display: inline-flex; flex: none; }
	.role { color: var(--muted-fg); }
	.status { display: inline-flex; flex-wrap: wrap; align-items: center; gap: var(--space-1); margin-left: auto; color: var(--muted-fg); font-variant-numeric: tabular-nums; }
	.mark { display: inline-flex; color: var(--status-done); }
	.working .mark { color: var(--status-working); }
	.waiting .mark { color: var(--status-waiting); }
	.ended .mark, .outcome { color: var(--ansi-1); }
	.phone { padding: var(--space-2) var(--space-4); font-size: var(--font-size-md); }
</style>
