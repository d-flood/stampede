<script lang="ts">
	import { color, phases } from '#lib/chat/agents.ts';
	import SubagentDot from '#lib/chat/SubagentDot.svelte';
	import SubagentRow from '#lib/chat/SubagentRow.svelte';
	import type { Item, Subagent } from '#lib/device.svelte.ts';
	import ListItem from '#lib/ui/ListItem.svelte';

	let { workflow, path, main, onopen, onattend }: { workflow: Subagent; path: string[]; main: Item[]; onopen(path: string[]): void; onattend(subagent: string): void } = $props();

	const groups = $derived(phases(workflow));
</script>

{#each groups as { title, subagents, queued } (title)}
	{@const heading = title ?? (groups.length > 1 ? 'Other Subagents' : 'Subagents')}
	{@const total = subagents.length + queued.length}
	<section class="phase" aria-label={heading}>
		<h3>
			<span class="title">{heading}</span>
			{#if total}<span class="count">{subagents.filter(({ status }) => status === 'done').length}/{total}</span>{/if}
		</h3>
		{#if total}
			<ul>
				{#each subagents as subagent (subagent.id)}
					{@const attempt = workflow.workflow?.attempts?.[subagent.id]}
					<li>
						<ListItem element="button" onclick={() => (subagent.status === 'waiting' ? onattend(subagent.id) : onopen([...path, subagent.id]))}>
							<SubagentRow subagent={{ ...subagent, name: undefined }} color={color(main, [...path, subagent.id])} retry={attempt && attempt - 1} />
						</ListItem>
					</li>
				{/each}
				{#each queued as label, index (index)}
					<li class="queued"><SubagentDot color="var(--muted-fg)" /><span class="label">{label}</span><span class="state">queued</span></li>
				{/each}
			</ul>
		{:else}
			<p>{workflow.status === 'done' ? 'No Subagents' : 'Not started'}</p>
		{/if}
	</section>
{/each}

<style>
	.phase { display: flex; flex-direction: column; }
	h3 { display: flex; align-items: baseline; gap: var(--space-2); margin: 0; font-size: inherit; font-weight: 600; }
	.title { min-width: 0; overflow-wrap: anywhere; }
	.count, .state { flex: none; color: var(--muted-fg); font-size: var(--font-size-sm); font-variant-numeric: tabular-nums; }
	.count { font-weight: normal; }
	ul { margin: 0 calc(-1 * var(--space-2)); padding: 0; list-style: none; }
	.queued { display: flex; box-sizing: border-box; align-items: center; gap: var(--space-2); min-height: var(--target-min); padding: var(--space-1) var(--space-2); color: var(--muted-fg); }
	.label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
	p { margin: 0; color: var(--muted-fg); font-size: var(--font-size-sm); }
</style>
