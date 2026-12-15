<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
	<path d="M1.5 12C1.5 6.2 6 1 12 1S23.5 5.6 23.5 12a2.5 2.5 0 0 1-5 0C18.5 8.4 15.9 5 12 5S4.5 7.9 4.5 12a1.5 1.5 0 0 1-3 0Z" />
	<circle cx="5.6" cy="18.4" r="1.7" opacity=".85" />
	<circle cx="12" cy="21" r="1.5" opacity=".6" />
	<circle cx="18.4" cy="18.4" r="1.3" opacity=".35" />
</svg>

<style>
	svg {
		flex: none;
		width: 1.2em;
		height: 1.2em;
		animation: orbit calc(6 * var(--dur-med)) cubic-bezier(0.36, 0.24, 0.64, 0.76) var(--pulse);
	}

	@keyframes orbit {
		to { transform: rotate(1turn); }
	}
</style>
