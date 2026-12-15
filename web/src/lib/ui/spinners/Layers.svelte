<svg viewBox="0 0 100 100" aria-hidden="true">
	{#each [3, 2, 1, 0] as layer}
		<g transform="translate(0 {14 + layer * 16})" style:--layer={layer}>
			<path d="M5 0 50 -13 95 0 50 15Z" />
			<path class="edge" d="M5 0 50 15 95 0V7L50 22 5 7Z" />
		</g>
	{/each}
</svg>

<style>
	svg {
		flex: none;
		width: 1.2em;
		height: 1.2em;
		fill: currentColor;
	}

	.edge { fill: color-mix(in oklab, currentColor 60%, var(--color-bg)); }

	g {
		--step: calc(8 * var(--dur-med));
		animation: stack calc(4 * var(--step)) linear calc(-1 * var(--layer) * var(--step)) var(--pulse);
	}

	@keyframes stack {
		from { transform: translateY(14%); opacity: 0; }
		24% { opacity: 1; }
		72% { opacity: 1; }
		to { transform: translateY(78%); opacity: 0; }
	}
</style>
