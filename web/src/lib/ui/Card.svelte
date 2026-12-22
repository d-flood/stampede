<script lang="ts">
	import ProgressLine from '#lib/ui/ProgressLine.svelte';
	import type { HTMLButtonAttributes } from 'svelte/elements';

	/** A `div` card holds its own controls, which a `button` card cannot nest. */
	let { primary = false, element = 'button', busy, children, ...rest }: HTMLButtonAttributes & { primary?: boolean; element?: 'button' | 'div'; busy?: boolean } = $props();
</script>

<svelte:element this={element} type={element === 'button' ? 'button' : undefined} class={['card', { primary, progress: busy !== undefined }]} aria-busy={busy || undefined} {...rest}>
	{@render children?.()}
	{#if busy !== undefined}<ProgressLine active={busy} />{/if}
</svelte:element>

<style>
	.card {
		display: block;
		box-sizing: border-box;
		width: 100%;
		min-width: 0;
		padding: var(--space-3);
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
		background: var(--surface-1);
		color: var(--color-fg);
		font: inherit;
		text-align: start;
		transition:
			background var(--dur-fast),
			border-color var(--dur-fast);
	}

	.progress {
		position: relative;
		overflow: clip;
	}

	button.card {
		cursor: pointer;
	}

	button.card:hover:not(:disabled) {
		border-color: var(--border-strong);
		background: var(--hover);
	}

	.card:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	.card:disabled {
		opacity: 0.5;
		cursor: default;
	}

	.primary,
	button.primary:hover:not(:disabled) {
		border-color: var(--selected-border);
	}
</style>
