<script lang="ts">
	import { nameOf, revisions } from '#lib/assistants.svelte.ts';
	import HomeItem from '#lib/chat/HomeItem.svelte';
	import { openMemory, proposal, roles, type Proposal } from '#lib/memory.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import IdentificationCard from '~icons/ph/identification-card';

	/** Points from a Chat to a change an Assistant proposed to itself, which the user decides on there. */
	let { proposalId, active = true }: { proposalId: string; active?: boolean } = $props();

	let found = $state.raw<Proposal>();
	let failed = $state<string>();
	const who = $derived(nameOf(found?.assistant));
	const outcomes = $derived({
		open: `Waits for your review at ${who}. Nothing changes until you approve it there.`,
		approved: 'You approved this change.',
		declined: 'You declined this. Nothing changed.',
		replaced: `${who} proposed another version since.`
	});
	const changes = $derived(revisions('taught'));

	$effect(() => {
		void changes;
		if (!active) return;
		let stale = false;
		proposal(proposalId).then((next) => !stale && ((found = next), (failed = undefined)), (error: Error) => !stale && (failed = error.message));
		return () => (stale = true);
	});
</script>

<HomeItem icon={IdentificationCard} name={found ? `Change to ${roles[found.role].file}` : `Change to ${who}`} summary={found ? outcomes[found.status] : failed ?? 'Checking…'}>
	{#if found?.status === 'open'}<Button variant="primary" onclick={() => openMemory(found!.assistant, proposalId)}>Review at {who}</Button>{/if}
</HomeItem>
