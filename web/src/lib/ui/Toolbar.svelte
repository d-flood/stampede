<script lang="ts">
	import { basename } from '#lib/paths.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import type { Snippet } from 'svelte';

	type Props = { projectId?: string; path?: string; title?: string; deleted?: boolean; wrap?: boolean; prose?: boolean; children?: Snippet };

	let { projectId, path, title, deleted = false, wrap = false, prose = false, children }: Props = $props();
</script>

<div class="toolbar" class:wrap class:prose>
	{#if path !== undefined}
		{@const cut = path.length - basename(path, projectHost(projectId ?? '')).length}
		<span class="path" title={title ?? path}>{path.slice(0, cut)}<span class="name">{path.slice(cut)}</span></span>
	{/if}
	{#if deleted}<span class="deleted">deleted on disk</span>{/if}
	{@render children?.()}
</div>

<style>
	.toolbar {
		display: flex;
		flex: none;
		align-items: center;
		justify-content: flex-end;
		gap: var(--space-2);
		min-height: var(--target-min);
		padding: 0 var(--space-1) 0 var(--space-3);
		border-bottom: var(--border-width) solid var(--border);
	}

	.prose {
		justify-content: flex-start;
		padding: var(--space-2) var(--space-3);
	}

	.wrap {
		flex-wrap: wrap;
	}

	.path {
		flex: 1;
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.name {
		color: var(--color-fg);
	}

	.wrap .path {
		flex-basis: 8rem;
	}

	.deleted {
		flex: none;
		color: var(--status-waiting);
		font-size: var(--font-size-sm);
	}
</style>
