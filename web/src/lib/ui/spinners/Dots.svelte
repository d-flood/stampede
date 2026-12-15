<span class="dots" aria-hidden="true"><span></span><span></span><span></span></span>

<style>
	.dots {
		display: flex;
		flex: none;
		gap: var(--space-1);
	}

	.dots span {
		width: var(--space-1);
		height: var(--space-1);
		border-radius: 50%;
		background: currentColor;
		animation: wave calc(6 * var(--dur-med)) ease-in-out var(--pulse);
	}

	.dots span:first-child { animation-delay: calc(-2 * var(--dur-med)); }
	.dots span:nth-child(2) { animation-delay: calc(-1 * var(--dur-med)); }

	@keyframes wave {
		0%, 75%, 100% { opacity: 0.55; transform: scale(0.9); }
		25% { opacity: 1; transform: translateY(-50%) scale(1.25); }
	}
</style>
