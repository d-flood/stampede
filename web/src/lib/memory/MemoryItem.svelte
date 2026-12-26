<script lang="ts">
	import { nameOf, revisions } from '#lib/assistants.svelte.ts';
	import HomeItem from '#lib/chat/HomeItem.svelte';
	import { change, openMemory, standing, type Standing } from '#lib/memory.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Brain from '~icons/ph/brain';

	/** Shows a memory as it is now. `revision` is of the save this Chat made, which can be undone until something else changes it. */
	let { memoryId, revision, active = true }: { memoryId: string; revision?: number; active?: boolean } = $props();

	let found = $state.raw<Standing>();
	let failed = $state<string>();
	let busy = $state(false);
	const changes = $derived(revisions('taught'));
	const who = $derived(nameOf(found?.assistant));
	const fact = $derived(found?.fact);
	const summary = $derived(failed ?? (fact ? fact.content : found?.status === 'forgotten' ? 'You forgot this. The conversation stays in History.' : found ? `Undone. ${who} doesn’t remember it.` : 'Checking…'));

	$effect(() => {
		void changes;
		if (!active) return;
		let stale = false;
		standing(memoryId).then((next) => !stale && ((found = next), (failed = undefined)), (error: Error) => !stale && (failed = error.message));
		return () => (stale = true);
	});

	const guess = $derived(fact?.origin === 'inferred');
	const name = $derived(!revision ? `${who}’s memory` : guess ? `${who} guessed this` : fact?.origin === 'stated' ? `${who} learned this` : `Saved to ${who}’s memory`);

	async function act(action: 'confirm' | 'undo') {
		busy = true;
		try {
			await change(memoryId, fact!.revision, { action });
		} catch (error) {
			failed = (error as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<HomeItem icon={Brain} {name} {summary}>
	{#if fact}
		{#if guess}<Button disabled={busy} onclick={() => act('confirm')}>Confirm</Button>{/if}
		{#if fact.revision === revision}<Button disabled={busy} onclick={() => act('undo')}>Undo</Button>{/if}
		<Button onclick={() => openMemory(found!.assistant, memoryId)}>Show at {who}</Button>
	{/if}
</HomeItem>
