<script lang="ts">
	import { home } from '#lib/assistants.svelte.ts';
	import { inspect, lacking, openIntegrations, problem, type Review } from '#lib/integrations.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import PuzzlePiece from '~icons/ph/puzzle-piece';

	/** Points from a Chat to an integration at Home, where alone the user can review, decide or run it. */
	let { integrationId, name, active = true }: { integrationId: string; name: string; active?: boolean } = $props();

	const id = $props.id();
	let review = $state.raw<Review>();
	let failed = $state<string>();
	const changes = $derived(home()?.integrated);
	const summary = $derived.by(() => {
		if (!review) return failed ?? 'Checking with Home…';
		if (review.status === 'declined') return 'You declined this. Nothing was installed.';
		if (review.status === 'removed') return 'You removed this from Home.';
		if (review.pending) return review.active ? 'A new version waits for your review at Home. The approved one stays in use.' : 'Waits for your review at Home. Until you approve it there, nothing is installed, runs or connects.';
		if (review.server) {
			if (review.server.checking) return 'Approved at Home. Stampede is checking it…';
			if (problem(review.server)) return `Not usable now. ${problem(review.server)}`;
			if (!review.server.report) return 'Approved at Home, but not checked yet.';
			const on = review.server.tools.filter(({ enabled, offered }) => enabled && offered).length;
			return on ? `Connected, with ${on} of ${review.server.tools.length} tools turned on for Home.` : 'Connected. Turn on the tools Home may use.';
		}
		return review.active?.kind === 'script' ? 'Approved at Home. Only you can run it.' : 'Approved at Home, which reads it when a task calls for it.';
	});

	$effect(() => {
		void changes;
		if (!active) return;
		let stale = false;
		inspect(integrationId).then((found) => !stale && ((review = found), (failed = undefined)), (error: Error) => !stale && (failed = error.message));
		return () => (stale = true);
	});
</script>

<Card element="div" role="group" aria-labelledby="{id}-name">
	<div class="item">
		<span class="icon"><PuzzlePiece aria-hidden="true" /></span>
		<div class="text">
			<h4 id="{id}-name">{name}</h4>
			<p>{summary}</p>
		</div>
		{#if review?.pending}<Button variant="primary" onclick={() => openIntegrations(integrationId)}>Review at Home</Button>
		{:else if review?.active}<Button onclick={() => openIntegrations(integrationId)}>{review.active.kind === 'script' ? 'Run at Home' : lacking(review.server) ? 'Set up at Home' : problem(review.server) ? 'Repair at Home' : 'Show at Home'}</Button>{/if}
	</div>
</Card>

<style>
	.item {
		display: flex;
		flex-wrap: wrap;
		align-items: flex-start;
		gap: var(--space-2);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
	}

	.icon {
		display: inline-flex;
		flex: none;
		align-items: center;
		height: 1lh;
		color: var(--muted-fg);
	}

	.text {
		flex: 1 1 14rem;
		min-width: 0;
	}

	h4,
	p {
		margin: 0;
		overflow-wrap: anywhere;
	}

	h4 {
		font-size: inherit;
		font-weight: 600;
	}

	p {
		color: var(--muted-fg);
	}
</style>
