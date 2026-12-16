<script lang="ts">
	import { pace } from '#lib/ui/pace.ts';

	let { wide = false }: { wide?: boolean } = $props();

	const compact = [[0, 1, 0], [4, 0, 1], [8, 1, 1]];
	const expanded = [[0, 1, 0], [3, 0, 1], [6, 1, 1], [9, 2, 0]];
</script>

<!-- Animates only the transform and opacity of HTML boxes: Chrome lays out and paints moving SVG shapes on every frame. -->
<span class="relay" class:wide onanimationstart={pace} aria-hidden="true">
	<span class="lane">
		{#each wide ? expanded : compact as [beat, x, y]}
			<span class="tile" style:--beat={beat} style:--x={x} style:--y={y}></span>
		{/each}
	</span>
</span>

<style>
	.relay {
		--step: var(--dur-relay-step);
		--unit: 0.012em;
		position: relative;
		display: block;
		flex: none;
		width: calc(100 * var(--unit));
		height: calc(100 * var(--unit));
	}

	.wide {
		--unit: 0.015em;
		width: calc(144 * var(--unit));
	}

	.lane {
		position: absolute;
		top: calc(8 * var(--unit));
		left: calc(12 * var(--unit));
		transform: skewX(-5deg);
		transform-origin: 0 0;
	}

	.tile {
		position: absolute;
		width: calc(38 * var(--unit));
		height: calc(38 * var(--unit));
		border-radius: calc(4 * var(--unit));
		background: color-mix(in oklab, currentColor 84%, var(--color-fg));
		opacity: 0.9;
		transform: translate(calc(118% * var(--x)), calc(118% * var(--y)));
	}

	@media (prefers-reduced-motion: no-preference) {
		.tile {
			animation: compact calc(12 * var(--step)) ease-in-out infinite, light calc(3 * var(--step)) ease-in-out infinite;
			animation-delay: calc(-1 * var(--beat) * var(--step));
		}

		.wide .tile {
			animation-name: expanded, light;
			animation-duration: calc(12 * var(--step)), calc(2 * var(--step));
		}
	}

	/* Each tile takes twelve beats to return, waiting between moves for its neighbour. */
	@keyframes compact {
		0%, 83.333%, 100% { transform: translate(118%, 0); }
		8.333%, 25% { transform: translate(0, 0); }
		33.333%, 50% { transform: translate(0, 118%); }
		58.333%, 75% { transform: translate(118%, 118%); }
	}

	@keyframes expanded {
		0%, 91.667%, 100% { transform: translate(118%, 0); }
		8.333%, 16.667% { transform: translate(0, 0); }
		25%, 33.333% { transform: translate(0, 118%); }
		41.667%, 50% { transform: translate(118%, 118%); }
		58.333%, 66.667% { transform: translate(236%, 118%); }
		75%, 83.333% { transform: translate(236%, 0); }
	}

	@keyframes light {
		0%, 100% { opacity: 0.9; }
		20% { opacity: 1; }
		50% { opacity: 0.6; }
	}
</style>
