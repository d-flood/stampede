<script lang="ts">
	import { LoadingMark } from '#lib/ui/spinners.ts';

	/** `still` drops the moving mark, for what waits its turn. */
	let { label, percent, still = false }: { label: string; percent?: number; still?: boolean } = $props();
</script>

<p role="status">
	{#if !still}<LoadingMark />{/if}
	{label}
	{#if percent !== undefined}<span aria-hidden="true">{percent}%</span>{/if}
</p>

<style>
	p {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		margin: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	span {
		min-width: 4ch;
		font-variant-numeric: tabular-nums;
		text-align: end;
	}
</style>
