<script lang="ts">
	import type { LineTotals } from '#lib/git.ts';

	let { totals }: { totals: LineTotals } = $props();
</script>

{#if totals.complete}
	<span class="lines"><span class="added">+{totals.added}</span> <span class="deleted">−{totals.deleted}</span></span>
{:else}
	<span class="incomplete">Line count incomplete</span>
{/if}

<style>
	.lines,
	.incomplete {
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
	}

	.lines {
		display: inline-flex;
		flex-wrap: wrap;
		column-gap: var(--space-1);
	}

	.added {
		color: var(--git-added);
	}

	.deleted {
		color: var(--git-deleted);
	}

	.incomplete {
		color: var(--muted-fg);
	}
</style>
