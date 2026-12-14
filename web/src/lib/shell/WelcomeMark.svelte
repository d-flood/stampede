<script lang="ts">
	function firstWelcome() {
		const key = 'stampede.welcomed';
		try {
			if (sessionStorage.getItem(key)) return false;
			sessionStorage.setItem(key, '1');
			return !matchMedia('(prefers-reduced-motion: reduce)').matches;
		} catch {
			return false;
		}
	}

	const unfold = firstWelcome();
</script>

<svg viewBox="0 0 264 164" aria-hidden="true" class:unfold>
	<g style="transform-origin: 104px 96px; --axis: 84,-24,0; --step: 3">
		<path fill="#ba361b" d="m104 96 84-24-15 48 38 8 10 27-20-17-43-4-16-29-28 28-29 5-13 18H58l19-30 20-4z"/>
		<path fill="#ec541c" d="m144 104 44-32-15 48-21 5z"/>
		<path fill="#ff7025" d="m58 156 19-30 20-4 17 11-29 5-13 18z"/>
		<path fill="#a62f1a" d="m104 96 71-32 13 16-52 27z"/>
	</g>
	<g style="transform-origin: 172px 34px; --axis: -11,38,0; --step: 4">
		<path fill="#d54417" d="m191 62 30-2 9 11-5 4-7-6-22 7z"/>
	</g>
	<path fill="#f45c18" d="M105 46.4 110 46 172 34 176 29.2 165 72 161 72 104 96 99 94Z" />
	<g style="transform-origin: 110px 46px; --axis: -6,50,0; --step: 1">
		<path fill="#f45c18" d="M3 55 110 46 104 96Z" />
	</g>
	<g style="transform-origin: 172px 34px; --axis: -11,38,0; --step: 4">
		<path fill="#f45c18" d="M172 34 198 3 243 9 259 25 227 32 250 42 245 47 209 45 196 71 214 80 209 90 206 84 161 72Z" />
		<circle cx="221" cy="18" r="4.5" fill="#fff2d6"/>
	</g>
	<g style="transform-origin: 104px 96px; --axis: 68,-62,0; --step: 6">
		<path fill="#ffdfaf" d="m104 96 68-62-14 45z"/>
		<path fill="#c53c17" d="m158 79 14-45v41z"/>
	</g>
</svg>

<style>
	svg {
		width: calc(4 * var(--space-6));
		flex: none;
	}

	.unfold g {
		animation: fold calc(2 * var(--dur-med)) var(--ease-out) calc(var(--step) * var(--dur-fast)) backwards;
	}

	@keyframes fold {
		from {
			transform: rotate3d(var(--axis), -90deg);
			opacity: 0;
		}
		20% { opacity: 1; }
		to { transform: rotate3d(var(--axis), 0deg); }
	}
</style>
