<script lang="ts">
	import type { Snippet } from 'svelte';

	let { active, pending, children }: { active: boolean; pending?: () => void | (() => void); children: Snippet } = $props();
	let visited = $state(false);

	$effect(() => {
		if (active) visited = true;
		else if (!visited) return pending?.();
	});
</script>

{#if active || visited}
	{@render children()}
{/if}
