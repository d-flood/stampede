<script lang="ts">
	import { animate, easeInOut } from '#lib/ui/pace.ts';

	function run(root: HTMLElement) {
		const dots = [...root.querySelectorAll<HTMLElement>('span')];
		const duration = 1200;
		const delays = [400, 200, 0];
		const lastT = new Array<string>(dots.length).fill('');
		const lastO = new Array<string>(dots.length).fill('');

		return animate(root, (now, reset) => {
			for (let i = 0; i < dots.length; i++) {
				const p = reset ? 0 : (((now + delays[i]) % duration) + duration) % duration / duration;
				let wave = 0;
				if (p < 0.25) wave = easeInOut(p / 0.25);
				else if (p < 0.75) wave = 1 - easeInOut((p - 0.25) / 0.5);
				const t = `translateY(${(-50 * wave).toFixed(1)}%) scale(${(0.9 + 0.35 * wave).toFixed(2)})`;
				const o = (0.55 + 0.45 * wave).toFixed(2);
				if (t !== lastT[i]) {
					dots[i].style.transform = t;
					lastT[i] = t;
				}
				if (o !== lastO[i]) {
					dots[i].style.opacity = o;
					lastO[i] = o;
				}
			}
		});
	}
</script>

<span class="dots" {@attach run} aria-hidden="true"><span></span><span></span><span></span></span>

<style>
	.dots {
		display: flex;
		flex: none;
		gap: var(--space-1);
		contain: layout style;
	}

	.dots span {
		width: var(--space-1);
		height: var(--space-1);
		border-radius: 50%;
		background: currentColor;
		opacity: 0.55;
		transform: scale(0.9);
	}
</style>
