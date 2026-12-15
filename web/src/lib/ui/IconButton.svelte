<script lang="ts">
	import type { HTMLButtonAttributes } from 'svelte/elements';

	let { label, pressed, children, ...rest }: HTMLButtonAttributes & { label: string; pressed?: boolean } = $props();
</script>

<button aria-label={label} aria-pressed={pressed} {...rest}>{@render children?.()}</button>

<style>
	button {
		display: inline-grid;
		flex: none;
		place-items: center;
		min-width: var(--target-min);
		min-height: var(--target-min);
		padding: 0 var(--space-1);
		border: none;
		border-radius: var(--radius-sm);
		background: none;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		white-space: nowrap;
		cursor: pointer;
		transition:
			background var(--dur-fast),
			color var(--dur-fast);
	}

	button :global(svg) {
		font-size: var(--font-size-lg);
	}

	button[data-state='open'] {
		background: var(--hover);
		color: var(--color-fg);
	}

	/* Touch screens keep :hover after a tap, which would leave the button lit. */
	@media (hover: hover) {
		button:hover:not(:disabled) {
			background: var(--hover);
			color: var(--color-fg);
		}
	}

	button:active:enabled {
		background: var(--surface-3);
	}

	button[aria-pressed='true'] {
		background: var(--accent);
		color: var(--color-bg);
	}

	button[aria-pressed='true']:enabled:is(:hover, :active) {
		background: color-mix(in oklab, var(--accent), var(--color-fg) 8%);
		color: var(--color-bg);
	}

	button:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	button:disabled {
		opacity: 0.5;
		cursor: default;
	}
</style>
