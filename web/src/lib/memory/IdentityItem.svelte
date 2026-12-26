<script lang="ts">
	import { home } from '#lib/assistants.svelte.ts';
	import HomeItem from '#lib/chat/HomeItem.svelte';
	import { openMemory, proposal, roles, type Proposal } from '#lib/memory.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import IdentificationCard from '~icons/ph/identification-card';

	/** Points from a Chat to a change Home proposed to itself, which the user decides on at Home. */
	let { proposalId, active = true }: { proposalId: string; active?: boolean } = $props();

	const outcomes = {
		open: 'Waits for your review at Home. Nothing changes until you approve it there.',
		approved: 'You approved this change.',
		declined: 'You declined this. Nothing changed.',
		replaced: 'Home proposed another version since.'
	};
	let found = $state.raw<Proposal>();
	let failed = $state<string>();
	const changes = $derived(home()?.taught);

	$effect(() => {
		void changes;
		if (!active) return;
		let stale = false;
		proposal(proposalId).then((next) => !stale && ((found = next), (failed = undefined)), (error: Error) => !stale && (failed = error.message));
		return () => (stale = true);
	});
</script>

<HomeItem icon={IdentificationCard} name={found ? `Change to ${roles[found.role].file}` : 'Change to Home'} summary={found ? outcomes[found.status] : failed ?? 'Checking with Home…'}>
	{#if found?.status === 'open'}<Button variant="primary" onclick={() => openMemory(proposalId)}>Review at Home</Button>{/if}
</HomeItem>
