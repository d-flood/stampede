<script lang="ts">
	import ProgressLine from '#lib/ui/ProgressLine.svelte';
	import Tooltip from '#lib/ui/Tooltip.svelte';
	import { mergeProps } from 'bits-ui';
	import type { HTMLAnchorAttributes, HTMLButtonAttributes } from 'svelte/elements';

	type Props = HTMLButtonAttributes & Pick<HTMLAnchorAttributes, 'href' | 'target' | 'rel'> & { variant?: 'default' | 'primary' | 'outline' | 'ghost' | 'danger' | 'link'; tone?: 'danger'; size?: 'sm' | 'lg'; round?: boolean; tip?: string; busy?: boolean };

	let { variant = 'default', tone, size, round = false, tip, busy, children: content, ...rest }: Props = $props();
</script>

{#snippet button(props: HTMLButtonAttributes)}
	<svelte:element this={'href' in props ? 'a' : 'button'} class={[variant, tone, size, { round, busy, progress: busy !== undefined }]} aria-busy={busy || undefined} {...props}>
		{@render content?.()}
		{#if busy !== undefined}<ProgressLine active={busy} />{/if}
	</svelte:element>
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
	:is(button, a) {
		box-sizing: border-box;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: var(--space-2);
		min-height: var(--target-min);
		padding: 0 var(--space-3);
		border: var(--border-width) solid var(--border-strong);
		border-radius: var(--radius-md);
		background: transparent;
		color: var(--color-fg);
		font: inherit;
		font-weight: 500;
		text-decoration: none;
		white-space: nowrap;
		cursor: pointer;
		transition:
			background var(--dur-fast),
			border-color var(--dur-fast),
			box-shadow var(--dur-fast),
			color var(--dur-fast),
			opacity var(--dur-fast),
			translate var(--dur-fast) var(--ease-out);
	}

	.primary:not(:disabled) {
		box-shadow: var(--shadow-control);
	}

	.default:not(:disabled):is(:hover, [data-state='open']),
	.outline:hover:not(:disabled) {
		border-color: var(--selected-border);
		background: var(--hover);
	}

	:is(button, a):active:not(:disabled) {
		translate: 0 var(--border-width);
		box-shadow: none;
	}

	:is(button, a):focus-visible {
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
		--action: var(--accent);
		--fill: var(--action);
		border-color: color-mix(in oklab, var(--fill), var(--color-fg) 10%);
		background: var(--fill);
		color: var(--color-bg);
		font-weight: 600;
	}

	.primary.danger {
		--action: var(--ansi-1);
	}

	.primary:hover:not(:disabled) {
		--fill: color-mix(in oklab, var(--action), var(--color-fg) 8%);
		background: var(--fill);
	}

	.primary:disabled {
		border-color: transparent;
		background: var(--surface-2);
		color: var(--muted-fg);
	}

	.primary.round:disabled {
		background: color-mix(in oklab, var(--card) 90%, var(--color-fg));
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
		--fill: color-mix(in oklab, var(--action) 22%, var(--surface-2));
		color: var(--color-fg);
	}

	.danger:not(.ghost, .primary, :disabled) {
		border-color: color-mix(in oklab, var(--ansi-1) 32%, transparent);
		background: transparent;
		color: var(--ansi-1);
	}

	.danger:not(.ghost, .primary):hover:not(:disabled) {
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
