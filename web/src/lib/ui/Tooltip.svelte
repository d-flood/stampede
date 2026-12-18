<script lang="ts">
	import { grouped } from '#lib/ui/TooltipGroup.svelte';
	import { Tooltip } from 'bits-ui';
	import { hasContext, type Snippet } from 'svelte';

	let { text = '', content, panel = false, align = 'center', open = $bindable(false), delayDuration = 400, disabled = false, ignoreNonKeyboardFocus = false, children }: { text?: string; content?: Snippet; panel?: boolean; align?: 'start' | 'center' | 'end'; open?: boolean; delayDuration?: number; disabled?: boolean; ignoreNonKeyboardFocus?: boolean; children: Snippet<[Record<string, unknown>]> } = $props();
	const inGroup = hasContext(grouped);
</script>

{#snippet root()}
	<Tooltip.Root bind:open {delayDuration} {ignoreNonKeyboardFocus}>
		<Tooltip.Trigger {disabled}>
			{#snippet child({ props })}
				{@render children(props)}
			{/snippet}
		</Tooltip.Trigger>
		<Tooltip.Portal>
			<Tooltip.Content {align} sideOffset={4} collisionPadding={8}>
				{#snippet child({ wrapperProps, props })}
					<div {...wrapperProps}>
						<div {...props} class="tooltip" class:panel role="tooltip">{#if content}{@render content()}{:else}{@const [first, ...rest] = text.split('\n')}{first}{#if rest.length}<span class="detail">{`\n${rest.join('\n')}`}</span>{/if}{/if}</div>
					</div>
				{/snippet}
			</Tooltip.Content>
		</Tooltip.Portal>
	</Tooltip.Root>
{/snippet}

{#if inGroup}
	{@render root()}
{:else}
	<Tooltip.Provider>{@render root()}</Tooltip.Provider>
{/if}

<style>
	.tooltip {
		z-index: 50;
		max-width: min(28rem, calc(100vw - 16px));
		padding: var(--space-2) var(--space-3);
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-sm);
		background: var(--surface-3);
		box-shadow: var(--shadow-float);
		color: var(--color-fg);
		font-family: var(--font-ui);
		font-size: var(--font-size-sm);
		line-height: 1.5;
		white-space: pre-line;
		overflow-wrap: anywhere;
	}

	.panel {
		box-sizing: border-box;
		width: min(23rem, 100vw - 2 * var(--space-3));
		max-height: var(--bits-floating-available-height);
		overflow-y: auto;
		padding: var(--space-6);
		border-radius: var(--radius-xl);
		background: var(--float);
	}

	.detail {
		color: var(--muted-fg);
	}
</style>
