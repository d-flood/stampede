<script lang="ts">
	import { home } from '#lib/assistants.svelte.ts';
	import HomeItem from '#lib/chat/HomeItem.svelte';
	import { change, openMemory, standing, type Standing } from '#lib/memory.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Brain from '~icons/ph/brain';

	/** Shows a memory as it is now. `revision` is of the save this Chat made, which can be undone until something else changes it. */
	let { memoryId, revision, active = true }: { memoryId: string; revision?: number; active?: boolean } = $props();

	let found = $state.raw<Standing>();
	let failed = $state<string>();
	let busy = $state(false);
	const changes = $derived(home()?.taught);
	const fact = $derived(found?.fact);
	const summary = $derived(failed ?? (fact ? fact.content : found?.status === 'forgotten' ? 'You forgot this. The conversation stays in History.' : found ? 'Undone. Home doesn’t remember it.' : 'Checking with Home…'));

	$effect(() => {
		void changes;
		if (!active) return;
		let stale = false;
		standing(memoryId).then((next) => !stale && ((found = next), (failed = undefined)), (error: Error) => !stale && (failed = error.message));
		return () => (stale = true);
	});

	async function undo() {
		busy = true;
		try {
			await change(memoryId, revision!, { action: 'undo' });
		} catch (error) {
			failed = (error as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<HomeItem icon={Brain} name={revision ? 'Saved to Home’s memory' : 'Home’s memory'} {summary}>
	{#if fact}
		{#if fact.revision === revision}<Button disabled={busy} {busy} onclick={undo}>Undo</Button>{/if}
		<Button onclick={() => openMemory(memoryId)}>Show at Home</Button>
	{/if}
</HomeItem>
