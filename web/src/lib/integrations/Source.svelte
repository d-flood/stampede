<script lang="ts">
	import Code from '#lib/chat/Code.svelte';

	/** Text to review in full before approving it. `path` names its language. */
	let { label, code, path, diff = false }: { label: string; code: string; path: string; diff?: boolean } = $props();
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex (A scrolling region needs keyboard access.) -->
<svelte:element this={diff ? 'div' : 'pre'} class="code" role="region" aria-label={label} tabindex="0"><Code code={diff ? code : code.replace(/\n$/, '')} {path} {diff} /></svelte:element>

<style>
	.code {
		max-height: 50vh;
		margin: 0;
		padding: var(--space-2) var(--space-3);
		overflow: auto;
		border-radius: var(--radius-md);
		background: var(--color-bg);
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
		line-height: 1.5;
		overflow-wrap: anywhere;
		tab-size: 4;
	}

	.code:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	pre.code,
	.code :global(.code-line) {
		white-space: pre-wrap;
	}

	.code :global(.added) {
		background: color-mix(in oklab, var(--git-added) 14%, transparent);
	}

	.code :global(.removed) {
		background: color-mix(in oklab, var(--git-deleted) 14%, transparent);
	}

	.code :global(.hunk) {
		color: var(--muted-fg);
	}
</style>
