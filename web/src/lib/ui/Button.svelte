<script lang="ts">
	import ProgressLine from '#lib/ui/ProgressLine.svelte';
	import Tooltip from '#lib/ui/Tooltip.svelte';
	import { mergeProps } from 'bits-ui';
	import type { HTMLButtonAttributes } from 'svelte/elements';

	type Props = HTMLButtonAttributes & { variant?: 'default' | 'primary' | 'outline' | 'ghost' | 'danger' | 'link'; tone?: 'danger'; size?: 'sm' | 'lg'; round?: boolean; tip?: string; busy?: boolean };

	let { variant = 'default', tone, size, round = false, tip, busy, children: content, ...rest }: Props = $props();
</script>

{#snippet button(props: HTMLButtonAttributes)}
	<button class={[variant, tone, size, { round, busy, progress: busy !== undefined }]} aria-busy={busy || undefined} {...props}>
		{@render content?.()}
		{#if busy !== undefined}<ProgressLine active={busy} />{/if}
	</button>
{/snippet}

{#if tip}
	<Tooltip text={tip} delayDuration={0} ignoreNonKeyboardFocus>
		{#snippet children(trigger)}
			{@render button(mergeProps(trigger, rest))}
		{/snippet}
	</Tooltip>
{:else}
	{@render button(rest)}
{/if}

<style>
	button {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: var(--space-2);
		min-height: var(--target-min);
		padding: 0 var(--space-3);
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-md);
		background: var(--raised);
		color: var(--color-fg);
		font: inherit;
		font-weight: 500;
		white-space: nowrap;
		cursor: pointer;
		transition:
			background var(--dur-fast),
			border-color var(--dur-fast),
			box-shadow var(--dur-fast),
			color var(--dur-fast),
			opacity var(--dur-fast),
			scale var(--dur-fast) var(--ease-out);
	}

	.default:enabled,
	.primary:enabled {
		box-shadow: var(--shadow-control);
	}

	.default:enabled:is(:hover, [data-state='open']) {
		border-color: var(--border-strong);
		background: color-mix(in lab, var(--raised) 95%, var(--color-fg));
	}

	button:active:not(:disabled) {
		scale: 0.98;
		box-shadow: none;
	}

	button:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	button:disabled {
		border-color: var(--border);
		background: var(--surface-1);
		color: var(--muted-fg);
		cursor: default;
	}

	.primary {
		--fill: var(--accent);
		border-color: color-mix(in oklab, var(--fill), var(--color-fg) 10%);
		background: var(--fill);
		color: var(--color-bg);
		font-weight: 600;
	}

	.primary:hover:not(:disabled) {
		--fill: color-mix(in oklab, var(--accent), var(--color-fg) 8%);
		background: var(--fill);
	}

	.primary:disabled {
		border-color: transparent;
		background: var(--surface-2);
		color: var(--muted-fg);
	}

	.primary.round:disabled {
		background: color-mix(in oklab, var(--fill) 65%, var(--muted-fg));
		color: var(--color-bg);
	}

	.outline {
		border-color: var(--border-strong);
		background: none;
	}

	.outline:hover:not(:disabled) {
		border-color: var(--selected-border);
		background: var(--surface-1);
	}

	.outline:disabled {
		background: none;
	}

	.ghost {
		border-color: transparent;
		background: none;
		box-shadow: none;
		color: var(--muted-fg);
	}

	.ghost:hover:not(:disabled),
	.ghost[data-state='open'] {
		background: var(--hover);
		color: var(--color-fg);
	}

	.ghost:disabled {
		border-color: transparent;
		background: none;
		opacity: 0.45;
	}

	.progress {
		position: relative;
		overflow: clip;
	}

	.busy {
		cursor: progress;
	}

	.primary.busy,
	.primary.busy:hover:not(:disabled) {
		--fill: color-mix(in oklab, var(--accent) 22%, var(--surface-2));
		color: var(--color-fg);
	}

	.danger:not(.ghost, :disabled) {
		border-color: color-mix(in oklab, var(--ansi-1) 32%, transparent);
		background: transparent;
		color: var(--ansi-1);
	}

	.danger:not(.ghost):hover:not(:disabled) {
		border-color: color-mix(in oklab, var(--ansi-1) 60%, transparent);
		background: color-mix(in oklab, var(--ansi-1) 8%, transparent);
	}

	.ghost.danger:not(:disabled) {
		color: var(--ansi-1);
	}

	.ghost.danger:hover:not(:disabled),
	.ghost.danger:focus-visible:not(:disabled) {
		background: color-mix(in oklab, var(--ansi-1) 12%, transparent);
		color: var(--ansi-1);
	}

	.sm {
		gap: var(--space-1);
		padding: 0 var(--space-2);
		border-radius: var(--radius-sm);
		font-size: var(--font-size-sm);
	}

	.lg {
		gap: var(--space-3);
		padding: 0 var(--space-4);
		font-size: var(--font-size-lg);
	}

	.round {
		width: max(var(--target-min), calc(2 * var(--space-6)));
		height: max(var(--target-min), calc(2 * var(--space-6)));
		padding: 0;
		border-radius: var(--radius-pill);
	}

	.link {
		padding: 0;
		border-color: transparent;
		background: none;
		box-shadow: none;
		color: var(--accent);
		font-weight: inherit;
	}

	.link:hover:not(:disabled) {
		background: none;
		text-decoration: underline;
	}

	.link:active:not(:disabled) {
		box-shadow: none;
	}

	.link:disabled {
		border-color: transparent;
		background: none;
	}
</style>
