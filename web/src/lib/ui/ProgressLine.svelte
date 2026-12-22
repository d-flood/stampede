<script lang="ts">
	/** Sweeps until `percent` says how much is done. */
	let { active, percent }: { active: boolean; percent?: number } = $props();
	const measured = $derived(percent !== undefined);
</script>

<span
	class={['line', { active, measured }]}
	style:--percent={percent}
	role={measured ? 'progressbar' : undefined}
	aria-label={measured ? 'Progress' : undefined}
	aria-valuenow={percent}
	aria-hidden={!measured}
></span>

<style>
	.line {
		position: absolute;
		inset: auto 0 0;
		height: calc(2 * var(--border-width));
		overflow: hidden;
		opacity: 0;
		pointer-events: none;
		transition: opacity var(--dur-med);
	}

	.active {
		opacity: 1;
		transition-delay: var(--dur-fast);
	}

	.line::before {
		position: absolute;
		inset: 0 auto 0 0;
		width: 40%;
		border-radius: var(--radius-pill);
		background: linear-gradient(90deg, transparent, var(--accent), transparent);
		content: '';
		translate: -100% 0;
	}

	.active::before {
		animation: sweep 1.1s var(--ease-out) var(--pulse);
	}

	.measured::before {
		width: calc(var(--percent) * 1%);
		background: var(--accent);
		transition: width var(--dur-med);
		animation: none;
		translate: none;
	}

	@media (prefers-reduced-motion: reduce) {
		.line:not(.measured)::before {
			width: 100%;
			translate: none;
		}
	}

	@keyframes sweep {
		to {
			translate: 250% 0;
		}
	}
</style>
