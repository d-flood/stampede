<script lang="ts">
	let { wide = false }: { wide?: boolean } = $props();

	const compact = [[0, 1, 0], [4, 0, 1], [8, 1, 1]];
	const expanded = [[0, 1, 0], [3, 0, 1], [6, 1, 1], [9, 2, 0]];
</script>

<svg class:wide viewBox={wide ? '0 0 144 100' : '0 0 100 100'} aria-hidden="true">
	<g transform="translate(12 8) skewX(-5)">
		{#each wide ? expanded : compact as [beat, x, y]}
			<rect transform="translate({45 * x} {45 * y})" width="38" height="38" rx="4" style:--beat={beat} />
		{/each}
	</g>
</svg>

<style>
	svg {
		--step: var(--dur-relay-step);
		--lit: color-mix(in oklab, currentColor 68%, var(--color-fg));
		--dim: color-mix(in oklab, currentColor 60%, var(--color-bg));
		width: 1.2em;
		height: 1.2em;
		flex: none;
		fill: currentColor;
	}

	.wide {
		width: 2.16em;
		height: 1.5em;
	}

	@media (prefers-reduced-motion: no-preference) {
		rect {
			transform-box: fill-box;
			animation: compact calc(12 * var(--step)) ease-in-out infinite, light calc(3 * var(--step)) ease-in-out infinite;
			animation-delay: calc(-1 * var(--beat) * var(--step));
		}

		.wide rect {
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
		0%, 100% { fill: currentColor; }
		20% { fill: var(--lit); }
		50% { fill: var(--dim); }
	}
</style>
