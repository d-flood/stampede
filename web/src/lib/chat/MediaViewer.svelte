<script lang="ts" module>
	export function viewInApp(event: MouseEvent): boolean {
		// Standalone windows have no browser chrome to return from a media URL.
		if (event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || !matchMedia('(display-mode: standalone)').matches) return false;
		event.preventDefault();
		return true;
	}
</script>

<script lang="ts">
	import Dialog from '#lib/ui/Dialog.svelte';

	let { open = $bindable(false), src, title, video = false }: { open?: boolean; src: string; title: string; video?: boolean } = $props();
</script>

<Dialog bind:open full wide {title}>
	{#if video}
		<video {src} controls playsinline muted aria-label={title}></video>
	{:else}
		<img {src} alt={title} />
	{/if}
</Dialog>

<style>
	img, video {
		flex: 1;
		box-sizing: border-box;
		width: 100%;
		min-height: 0;
		padding: var(--space-4);
		object-fit: contain;
	}
</style>
