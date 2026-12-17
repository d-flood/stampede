<script lang="ts">
	import { animate, RELAY_STEP } from '#lib/ui/pace.ts';

	const layers = [3, 2, 1, 0] as const;

	function run(canvas: HTMLCanvasElement) {
		const ctx = canvas.getContext('2d');
		if (!ctx) return;
		const step = 5 * RELAY_STEP;
		const duration = 4 * step;
		let topColor = '';
		let edgeColor = '';
		let cssW = 0;
		let cssH = 0;
		let dpr = 1;
		let dirty = true;

		function refresh() {
			dirty = true;
		}

		function syncStyle() {
			const style = getComputedStyle(canvas);
			topColor = style.color || '#888';
			edgeColor = style.borderColor || topColor;
			cssW = parseFloat(style.width) || 16;
			cssH = parseFloat(style.height) || 16;
			dpr = Math.min(window.devicePixelRatio || 1, 2);
			const bw = Math.max(1, Math.round(cssW * dpr));
			const bh = Math.max(1, Math.round(cssH * dpr));
			if (canvas.width !== bw || canvas.height !== bh) {
				canvas.width = bw;
				canvas.height = bh;
			}
			dirty = false;
		}

		return animate(canvas, (now, reset) => {
			if (dirty) syncStyle();
			const sx = cssW / 100;
			const sy = cssH / 100;
			ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
			ctx.clearRect(0, 0, cssW, cssH);
			for (let i = 0; i < layers.length; i++) {
				const layer = layers[i];
				const p = reset ? layer / 4 : (((now + layer * step) % duration) + duration) % duration / duration;
				const y = (reset ? 14 + 16 * layer : 14 + 64 * p) * sy;
				const o = reset ? 1 : p < 0.24 ? p / 0.24 : p <= 0.72 ? 1 : (1 - p) / 0.28;
				ctx.globalAlpha = Math.max(0, Math.min(1, o));
				ctx.save();
				ctx.translate(0, y);
				ctx.scale(sx, sy);
				ctx.fillStyle = topColor;
				ctx.beginPath();
				ctx.moveTo(5, 0);
				ctx.lineTo(50, -13);
				ctx.lineTo(95, 0);
				ctx.lineTo(50, 15);
				ctx.closePath();
				ctx.fill();
				ctx.fillStyle = edgeColor;
				ctx.beginPath();
				ctx.moveTo(5, 0);
				ctx.lineTo(50, 15);
				ctx.lineTo(95, 0);
				ctx.lineTo(95, 7);
				ctx.lineTo(50, 22);
				ctx.lineTo(5, 7);
				ctx.closePath();
				ctx.fill();
				ctx.restore();
			}
		}, refresh);
	}
</script>

<!-- Canvas-drawn on the shared pace clock: zero style recalcs, zero Layerize, zero full-screen repaints. -->
<canvas class="layers" {@attach run} aria-hidden="true"></canvas>

<style>
	.layers {
		display: block;
		flex: none;
		width: 1.2em;
		height: 1.2em;
		border: 0 solid color-mix(in oklab, currentColor 60%, var(--color-bg));
		contain: strict;
	}
</style>
