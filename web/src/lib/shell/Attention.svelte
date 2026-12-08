<script lang="ts">
	import { form } from '#lib/form.ts';
	import { openPanel } from '#lib/phone.svelte.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Popover from '#lib/ui/Popover.svelte';
	import type { Snippet } from 'svelte';
	import ChatsCircle from '~icons/ph/chats-circle';

	type Props = {
		count: number;
		/** The dropdown's Needs attention zone, given a way to close the dropdown. */
		children?: Snippet<[() => void]>;
	};

	let { count, children }: Props = $props();

	let open = $state(false);
</script>

{#snippet trigger(props: Record<string, unknown>)}
	<span class="trigger">
		<IconButton {...props} label="Attention list" title="Chats"><ChatsCircle /></IconButton>
		{#if count}<span class="count"><Badge tone="waiting" small>{count}</Badge></span>{/if}
	</span>
{/snippet}

{#if form() === 'phone'}
	{@render trigger({ onclick: () => openPanel('projects') })}
{:else}
	<Popover bind:open label="Attention list" side="right" align="end" offset={22} width="var(--attention-list)" flush {trigger}>
		{@render children?.(() => (open = false))}
	</Popover>
{/if}

<style>
	.trigger {
		position: relative;
		display: inline-grid;
	}

	.count {
		position: absolute;
		top: calc(-1 * var(--space-1));
		right: calc(-1 * var(--space-1));
		border-radius: var(--radius-pill);
		box-shadow: 0 0 0 calc(2 * var(--border-width)) var(--canvas);
		pointer-events: none;
	}
</style>
