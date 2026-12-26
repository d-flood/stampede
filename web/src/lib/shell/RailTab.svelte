<script lang="ts" module>
	import Menu from '#lib/ui/Menu.svelte';
	import type Tab from '#lib/ui/Tab.svelte';
	import type { ComponentProps, Snippet } from 'svelte';

	export type Entry = {
		display: ComponentProps<typeof Tab>;
		menu: ComponentProps<typeof Menu>['items'];
		select(): void;
		close?(): void;
		keydown?(event: KeyboardEvent): void;
	};
</script>

<script lang="ts">
	import IconButton from '#lib/ui/IconButton.svelte';
	import { linkTab } from '#lib/ui/link-tab.svelte.ts';
	import ListItem from '#lib/ui/ListItem.svelte';
	import TabIcon from '#lib/ui/TabIcon.svelte';
	import TabMarks from '#lib/ui/TabMarks.svelte';
	import { on } from 'svelte/events';
	import X from '~icons/ph/x';

	let { action, identity, active, context = true, grab, trigger, onselect }: {
		action: Entry;
		identity?: string;
		active?: boolean;
		context?: boolean;
		grab?(event: PointerEvent): void;
		trigger?: Snippet<[Record<string, unknown>]>;
		onselect?(): void;
	} = $props();
	const tab = $derived(action.display);

	function dragTab(node: HTMLElement) {
		return on(node, 'pointerdown', (event) => {
			if ((event.target as Element).closest('.item:not(:disabled)')) grab?.(event);
		});
	}
</script>

{#snippet button(props: Record<string, unknown>)}
	{#if trigger}
		{@render trigger(props)}
	{:else}
		<ListItem {...props} element="button" tabindex={0} disabled={tab.closing} aria-current={active || undefined}
			title={tab.tooltip ?? tab.label} onclick={onselect ?? action.select} onkeydown={action.keydown}>
			<span class="slot"><TabIcon variant={tab.variant} agent={tab.agent} label={tab.label} /></span>
			<span class="label" class:deleted={tab.deleted} class:ended={tab.ended}>{tab.label}{#if tab.against} · {tab.against}{/if}</span>
			<TabMarks status={tab.status} dirty={tab.dirty} fresh={tab.fresh} unseen={tab.unseen} failed={tab.failed} />
		</ListItem>
	{/if}
{/snippet}

<div class="tab" data-sort-ignore {@attach !!identity && linkTab(identity)} {@attach !!grab && dragTab}>
	{#if tab.closing}
		{@render button({})}
	{:else}
		<div class="target">
			{#if context}<Menu context items={action.menu} trigger={button} />{:else}{@render button({})}{/if}
		</div>
		{#if action.close}<span class="close"><IconButton label="{tab.ended ? 'Dismiss' : 'Close'} {tab.label}" onclick={action.close}><X /></IconButton></span>{/if}
	{/if}
</div>

<style>
	.tab {
		display: flex;
		align-items: center;
	}

	.target {
		container: rail-tab / inline-size;
		flex: 1;
		min-width: 0;
	}

	.close {
		display: flex;
	}

	@media (hover: hover) {
		.tab:not(:hover, :focus-within) .close {
			display: none;
		}
	}

	.tab:global([data-linked]) :global(.item) {
		box-shadow: inset 0 0 0 var(--border-width) var(--selected-border);
	}

	.slot {
		display: inline-grid;
		flex: none;
		place-items: center;
		width: 1.25em;
		height: 1.25em;
	}

	.label {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.deleted {
		text-decoration: line-through;
	}

	.ended {
		color: var(--muted-fg);
		font-style: italic;
	}
</style>
