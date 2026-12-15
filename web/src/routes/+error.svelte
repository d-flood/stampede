<script lang="ts">
	import { page } from '$app/state';
	import Button from '#lib/ui/Button.svelte';
	import { onMount } from 'svelte';
	import ArrowClockwise from '~icons/ph/arrow-clockwise';

	let { error }: { error: unknown } = $props();
	// Render failures reach the boundary without setting page.error.
	const fatal = $derived(!page.error || page.status === 500);

	function retry() {
		if (fatal && navigator.onLine && !document.hidden) location.reload();
	}

	onMount(() => {
		if (!fatal) return;
		if (!page.error) console.error(error);
		try {
			if (sessionStorage.getItem('reloadAfterError')) return;
			sessionStorage.setItem('reloadAfterError', 'true');
		} catch {
			return;
		}
		retry();
	});
</script>

<svelte:window ononline={retry} />
<svelte:document onvisibilitychange={retry} />

<main>
	{#if fatal}
		<h1>Stampede couldn’t load</h1>
		<Button onclick={() => location.reload()}><ArrowClockwise /> Reload</Button>
	{:else}
		<h1>{page.status}</h1>
		<p>{page.error?.message}</p>
	{/if}
</main>

<style>
	main {
		--border-strong: currentColor;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		min-height: 100dvh;
		gap: var(--space-4);
		color-scheme: light dark;
		background: var(--color-bg, Canvas);
		color: var(--color-fg, CanvasText);
	}

	h1 {
		margin: 0;
		font-size: var(--font-size-xl);
	}
</style>
