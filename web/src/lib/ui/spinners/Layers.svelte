<script lang="ts">
	import { pace } from '#lib/ui/pace.ts';
</script>

<!-- Animates each layer as its own SVG element: Chrome lays out and paints moving SVG shapes on every frame. -->
<span class="layers" onanimationstart={pace} aria-hidden="true">
	{#each [3, 2, 1, 0] as layer}
		<svg viewBox="0 0 100 100" style:--layer={layer}>
			<path d="M5 0 50 -13 95 0 50 15Z" />
			<path class="edge" d="M5 0 50 15 95 0V7L50 22 5 7Z" />
		</svg>
	{/each}
</span>

<style>
	.layers {
		position: relative;
		display: block;
		flex: none;
		width: 1.2em;
		height: 1.2em;
	}

	.edge { fill: color-mix(in oklab, currentColor 60%, var(--color-bg)); }

	svg {
		--step: calc(5 * var(--dur-relay-step));
		position: absolute;
		width: 100%;
		height: 100%;
		overflow: visible;
		fill: currentColor;
		transform: translateY(calc(14% + 16% * var(--layer)));
		animation: stack calc(4 * var(--step)) linear calc(-1 * var(--layer) * var(--step)) var(--pulse);
	}

	@keyframes stack {
		from { transform: translateY(14%); opacity: 0; }
		24% { opacity: 1; }
		72% { opacity: 1; }
		to { transform: translateY(78%); opacity: 0; }
	}
</style>
