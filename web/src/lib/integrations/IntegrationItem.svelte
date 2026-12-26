<script lang="ts">
	import HomeItem from '#lib/chat/HomeItem.svelte';
	import { nameOf, revisions } from '#lib/assistants.svelte.ts';
	import { inspect, lacking, openIntegrations, problem, type Review } from '#lib/integrations.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import PuzzlePiece from '~icons/ph/puzzle-piece';

	/** Points from a Chat to an integration at its Assistant, where alone the user can review, decide or run it. */
	let { integrationId, name, active = true }: { integrationId: string; name: string; active?: boolean } = $props();

	let review = $state.raw<Review>();
	let failed = $state<string>();
	const changes = $derived(revisions('integrated'));
	const who = $derived(nameOf(review?.assistant));
	const summary = $derived.by(() => {
		if (!review) return failed ?? 'Checking…';
		if (review.status === 'declined') return 'You declined this. Nothing was installed.';
		if (review.status === 'removed') return `You removed this from ${who}.`;
		if (review.pending) return review.active ? `A new version waits for your review at ${who}. The approved one stays in use.` : `Waits for your review at ${who}. Until you approve it there, nothing is installed, runs or connects.`;
		if (review.disabled) return `You turned this off, so ${who} can’t use it.`;
		if (review.server) {
			if (review.server.checking) return `Approved at ${who}. Stampede is checking it…`;
			if (problem(review.server)) return `Not usable now. ${problem(review.server)}`;
			if (!review.server.report) return `Approved at ${who}, but not checked yet.`;
			const on = review.server.tools.filter(({ enabled, offered }) => enabled && offered).length;
			return on ? `Connected, with ${on} of ${review.server.tools.length} tools turned on for ${who}.` : `Connected. Turn on the tools ${who} may use.`;
		}
		return review.active?.kind === 'script' ? `Approved at ${who}. Only you can run it.` : `Approved at ${who}, which reads it when a task calls for it.`;
	});

	$effect(() => {
		void changes;
		if (!active) return;
		let stale = false;
		inspect(integrationId).then((found) => !stale && ((review = found), (failed = undefined)), (error: Error) => !stale && (failed = error.message));
		return () => (stale = true);
	});
</script>

<HomeItem icon={PuzzlePiece} {name} {summary}>
	{#if review?.pending}<Button variant="primary" onclick={() => openIntegrations(review!.assistant, integrationId)}>Review at {who}</Button>
	{:else if review?.active}<Button onclick={() => openIntegrations(review!.assistant, integrationId)}>{review.active.kind === 'script' ? 'Run' : lacking(review.server) ? 'Set up' : problem(review.server) ? 'Repair' : 'Show'} at {who}</Button>{/if}
</HomeItem>
