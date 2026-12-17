<script lang="ts">
	import { animate, easeInOut, RELAY_STEP } from '#lib/ui/pace.ts';

	let { wide = false }: { wide?: boolean } = $props();

	const compact = [[0, 1, 0], [4, 0, 1], [8, 1, 1]] as const;
	const expanded = [[0, 1, 0], [3, 0, 1], [6, 1, 1], [9, 2, 0]] as const;

	// Segment keyframe tables: [startBeat, fromX, fromY, toX, toY] (each move takes 1 beat of a 12-beat cycle).
	const compactMoves: readonly [number, number, number, number, number][] = [
		[0, 1, 0, 0, 0],
		[3, 0, 0, 0, 1],
		[6, 0, 1, 1, 1],
		[9, 1, 1, 1, 0]
	];
	const expandedMoves: readonly [number, number, number, number, number][] = [
		[0, 1, 0, 0, 0],
		[2, 0, 0, 0, 1],
		[4, 0, 1, 1, 1],
		[6, 1, 1, 2, 1],
		[8, 2, 1, 2, 0],
		[10, 2, 0, 1, 0]
	];

	function position(beat: number, moves: readonly [number, number, number, number, number][]): [number, number] {
		const b = ((beat % 12) + 12) % 12;
		for (let i = moves.length - 1; i >= 0; i--) {
			const [start, fx, fy, tx, ty] = moves[i];
			if (b >= start) {
				const t = b - start;
				if (t >= 1) return [tx, ty];
				const e = easeInOut(t);
				return [fx + (tx - fx) * e, fy + (ty - fy) * e];
			}
		}
		return [1, 0];
	}

	function light(beat: number, period: number): number {
		const p = (((beat % period) + period) % period) / period;
		if (p < 0.2) return 0.9 + 0.1 * easeInOut(p / 0.2);
		if (p < 0.5) return 1 - 0.4 * easeInOut((p - 0.2) / 0.3);
		return 0.6 + 0.3 * easeInOut((p - 0.5) / 0.5);
	}

	function run(canvas: HTMLCanvasElement) {
		const ctx = canvas.getContext('2d');
		if (!ctx) return;
		const specs = wide ? expanded : compact;
		const moves = wide ? expandedMoves : compactMoves;
		const lightPeriod = wide ? 2 : 3;
		const unitsW = wide ? 144 : 100;
		const skew = Math.tan((-5 * Math.PI) / 180);
		let color = '';
		let cssW = 0;
		let cssH = 0;
		let dpr = 1;
		let dirty = true;

		function refresh() {
			dirty = true;
		}

		function syncStyle() {
			const style = getComputedStyle(canvas);
			color = style.color || '#888';
			cssW = parseFloat(style.width) || (wide ? 28 : 16);
			cssH = parseFloat(style.height) || (wide ? 20 : 16);
			dpr = Math.min(window.devicePixelRatio || 1, 2);
			const bw = Math.max(1, Math.round(cssW * dpr));
			const bh = Math.max(1, Math.round(cssH * dpr));
			if (canvas.width !== bw || canvas.height !== bh) {
				canvas.width = bw;
				canvas.height = bh;
			}
			dirty = false;
		}

		const off = animate(canvas, (now, reset) => {
			if (dirty) syncStyle();
			const u = cssW / unitsW;
			ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
			ctx.clearRect(0, 0, cssW, cssH);
			ctx.translate(12 * u, 8 * u);
			ctx.transform(1, 0, skew, 1, 0, 0);
			ctx.fillStyle = color;
			const tile = 38 * u;
			const step = tile * 1.18;
			const r = Math.min(4 * u, tile / 2);
			const beat = reset ? 0 : now / RELAY_STEP;
			for (let i = 0; i < specs.length; i++) {
				const [offset, restX, restY] = specs[i];
				const [x, y] = reset ? [restX, restY] : position(beat + offset, moves);
				ctx.globalAlpha = reset ? 0.9 : light(beat + offset, lightPeriod);
				ctx.beginPath();
				ctx.roundRect(x * step, y * step, tile, tile, r);
				ctx.fill();
			}
		}, refresh);

		return off;
	}
</script>

<!-- Canvas-drawn on the shared pace clock: zero style recalcs, zero Layerize, zero full-screen repaints. -->
<canvas class="relay" class:wide {@attach run} aria-hidden="true"></canvas>

<style>
	.relay {
		--unit: 0.012em;
		display: block;
		flex: none;
		width: calc(100 * var(--unit));
		height: calc(100 * var(--unit));
		contain: strict;
	}

	.wide {
		--unit: 0.015em;
		width: calc(144 * var(--unit));
	}
</style>
