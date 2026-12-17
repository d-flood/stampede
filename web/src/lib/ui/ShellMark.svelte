<script lang="ts">
	import { animate } from '#lib/ui/pace.ts';

	function blink(node: SVGElement) {
		const cursor = node.querySelector<SVGElement>('.cursor');
		if (!cursor) return;
		let last = '';
		return animate(node, (now, reset) => {
			const next = reset || (now % 1000) < 500 ? '1' : '0';
			if (next !== last) {
				cursor.style.opacity = next;
				last = next;
			}
		});
	}
</script>

<svg viewBox="0 0 16 16" {@attach blink} aria-hidden="true"><path d="M3 4.5 6.5 8 3 11.5" /><path class="cursor" d="M8.5 12H13" /></svg>

<style>
	svg { width: 1.2em; height: 1.2em; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; contain: strict; }
</style>
