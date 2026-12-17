<script lang="ts">
	import { animate, pulseOpacity } from '#lib/ui/pace.ts';

	let { color, pulse = false }: { color: string; pulse?: boolean } = $props();

	function run(node: HTMLElement) {
		if (!pulse) {
			node.style.opacity = '';
			return;
		}
		let last = '';
		return animate(node, (now, reset) => {
			const next = reset ? '1' : pulseOpacity(now).toFixed(2);
			if (next !== last) {
				node.style.opacity = next;
				last = next;
			}
		});
	}
</script>

<span class="dot" class:pulse style:background-color={color} {@attach run} aria-hidden="true"></span>

<style>
	.dot { display: inline-block; flex: none; width: 0.6em; height: 0.6em; border-radius: 50%; contain: strict; }
</style>
