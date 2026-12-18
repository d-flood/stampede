<script lang="ts">
	import { onMount } from 'svelte';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';

	let { chrome }: { chrome: boolean } = $props();
	const browser = navigator as Navigator & { install?: () => Promise<unknown> };
	let open = $state(true);
	let prompt = $state.raw<(() => Promise<unknown>) | undefined>(browser.install?.bind(browser));
	const recommendation = $derived(chrome ? '' : 'We recommend Chrome, but you can keep using this browser. ');
	const instructions = $derived(prompt
		? 'Open Stampede in its own window from your desktop.'
		: chrome
			? 'To open Stampede in its own window, choose Install page as app from Chrome’s Cast, save, and share menu.'
			: 'If your browser offers an install option, use it to open Stampede in its own window.');

	function dismiss() {
		open = false;
		localStorage.setItem('stampede-install-dismissed', '1');
	}

	function offered(event: Event) {
		if (!open || !('prompt' in event) || typeof event.prompt !== 'function') return;
		event.preventDefault();
		prompt = event.prompt.bind(event);
	}

	async function install() {
		try {
			await prompt?.();
			dismiss();
		} catch {
			prompt = undefined;
		}
	}

	onMount(() => {
		window.addEventListener('beforeinstallprompt', offered);
		window.addEventListener('appinstalled', dismiss);
		return () => {
			window.removeEventListener('beforeinstallprompt', offered);
			window.removeEventListener('appinstalled', dismiss);
		};
	});
</script>

<Dialog title="Install Stampede" description={recommendation + instructions} bind:open={() => open, dismiss}>
	{#snippet actions()}
		<Button variant={prompt ? 'ghost' : 'primary'} onclick={dismiss}>Continue in browser</Button>
		{#if prompt}<Button variant="primary" onclick={install}>Install Stampede</Button>{/if}
	{/snippet}
</Dialog>
