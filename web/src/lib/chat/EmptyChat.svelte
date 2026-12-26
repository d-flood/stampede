<script lang="ts">
	import { logos } from '#lib/chat/sessions.ts';
	import type { Agent } from '#lib/config.svelte.ts';
	import Kbd from '#lib/ui/Kbd.svelte';
	import GitBranch from '~icons/ph/git-branch';

	let { rig, agent, project, branch, note, files = true }: { rig: string; agent: Agent; project?: string; branch?: string; note?: string; files?: boolean } = $props();
	const Logo = $derived(logos[agent]);
	const hints = $derived([
		['/', 'Commands'],
		...(files ? [['@', 'Files']] : []),
		['!', 'Shell'],
		[';', 'Clips']
	]);
</script>

<section class="empty" aria-label="New Chat">
	<h2><Logo aria-hidden="true" />{rig}</h2>
	{#if project}
		<p class="where">
			<span>{project}</span>
			{#if branch}<span class="branch"><GitBranch role="img" aria-label="Branch" />{branch}</span>{/if}
		</p>
	{/if}
	{#if note}<p class="note">{note}</p>{/if}
	<ul class="hints" aria-label="Input hints">
		{#each hints as [key, label] (key)}<li><Kbd>{key}</Kbd>{label}</li>{/each}
	</ul>
</section>

<style>
	.empty {
		display: flex;
		flex: 1;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: var(--space-1);
		min-height: 100%;
		color: var(--muted-fg);
		text-align: center;
		font-family: var(--font-ui);
		font-size: var(--font-size-sm);
	}

	h2 {
		display: inline-flex;
		align-items: center;
		gap: var(--space-3);
		margin: 0 0 var(--space-1);
		color: var(--color-fg);
		font: 600 calc(1.5 * var(--font-size-base)) var(--font-ui);
		overflow-wrap: anywhere;
	}

	h2 :global(svg) {
		flex: none;
		width: 1.1em;
		height: 1.1em;
	}

	p {
		margin: 0;
		overflow-wrap: anywhere;
	}

	.note {
		max-width: 40ch;
		line-height: 1.5;
	}

	.where {
		display: flex;
		flex-wrap: wrap;
		justify-content: center;
		gap: 0 var(--space-3);
	}

	.branch {
		display: inline-flex;
		align-items: center;
		gap: var(--space-1);
	}

	.hints {
		display: flex;
		flex-wrap: wrap;
		justify-content: center;
		gap: var(--space-2) var(--space-4);
		margin: var(--space-4) 0 0;
		padding: 0;
		list-style: none;
	}

	.hints li {
		display: flex;
		align-items: baseline;
		gap: var(--space-1);
	}

</style>
