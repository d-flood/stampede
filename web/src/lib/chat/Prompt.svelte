<script lang="ts">
	import Caret from '#lib/ui/Caret.svelte';

	let { prompt }: { prompt: string } = $props();

	let open = $state(false);
	let long = $state(false);

	function measure(element: HTMLElement) {
		const observer = new ResizeObserver(() => {
			// Engines round the two heights differently, so a prompt that just fits can differ by a pixel.
			if (!open) long = element.scrollHeight - element.clientHeight > 1;
		});
		observer.observe(element);
		return () => observer.disconnect();
	}
</script>

<section class="prompt" aria-label="Prompt">
	<h3>Prompt</h3>
	<div class="text" class:open {@attach measure}>{prompt}</div>
	{#if long}
		<button class="toggle" aria-expanded={open} onclick={() => (open = !open)}><Caret />{open ? 'Show less' : 'Show more'}</button>
	{/if}
</section>

<style>
	.prompt { display: flex; flex-direction: column; align-items: flex-start; gap: var(--space-1); padding: var(--space-3) var(--space-4); border: var(--border-width) solid var(--border); border-radius: var(--radius-lg); background: var(--surface-1); }
	h3 { margin: 0; font-size: inherit; font-weight: 600; }
	.text { max-height: 2lh; overflow: hidden; white-space: pre-wrap; overflow-wrap: anywhere; }
	.text.open { max-height: none; }
	.toggle { display: inline-flex; align-items: center; gap: var(--space-1); min-height: var(--target-min); padding: 0; border: none; background: none; color: var(--muted-fg); font: inherit; font-size: var(--font-size-sm); cursor: pointer; }
	.toggle:hover { color: var(--color-fg); }
</style>
