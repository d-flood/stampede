<script lang="ts">
	import type { Snippet } from 'svelte';
	import Warning from '~icons/ph/warning';

	let { role, children }: { role?: 'alert' | 'status'; children: Snippet } = $props();
</script>

<div class="warning" {role}>
	<Warning aria-hidden="true" />
	<div>{@render children()}</div>
</div>

<style>
	.warning {
		display: flex;
		align-items: flex-start;
		gap: var(--space-2);
		color: var(--muted-fg);
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
		overflow-wrap: anywhere;
	}

	.warning > :global(svg) {
		flex: none;
		height: 1lh;
		color: var(--status-waiting);
	}

	[role='alert'] > :global(svg) {
		color: var(--ansi-1);
	}
</style>
