<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { HTMLAttributes } from 'svelte/elements';

	type Props = HTMLAttributes<HTMLSpanElement> & { tone?: 'neutral' | 'working' | 'waiting' | 'done' | 'soft' | 'outline'; small?: boolean; children: Snippet };

	let { tone = 'neutral', small = false, children, ...rest }: Props = $props();
</script>

<span class={tone} class:small {...rest}>{@render children()}</span>

<style>
	span {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: var(--space-1);
		box-sizing: border-box;
		min-width: 1.6em;
		height: 1.6em;
		padding: 0 var(--space-1);
		border-radius: var(--radius-pill);
		background: var(--surface-2);
		color: var(--color-fg);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
		font-weight: 600;
		line-height: 1;
		white-space: nowrap;
	}

	span :global(svg) {
		flex: none;
	}

	.small {
		min-width: 1.4em;
		height: 1.4em;
		padding: 0 0.3em;
		font-size: max(var(--font-size-caption), calc(var(--font-size-sm) - var(--border-width)));
	}

	.working {
		background: var(--status-working);
		color: var(--color-bg);
	}

	.waiting {
		background: var(--status-waiting);
		color: var(--color-bg);
	}

	.done {
		background: var(--status-done);
		color: var(--color-bg);
	}

	.soft,
	.outline {
		padding-inline: var(--space-2);
		border-radius: var(--radius-sm);
		font-weight: 500;
	}

	.soft {
		background: color-mix(in oklab, currentColor 10%, transparent);
		color: inherit;
	}

	.outline {
		border: var(--border-width) solid var(--border);
		background: none;
		color: var(--muted-fg);
	}
</style>
