<script lang="ts">
	import { automations, inspect, type Automation } from '#lib/automations.svelte.ts';
	import AutomationCard from '#lib/automations/AutomationCard.svelte';
	import Loading from '#lib/ui/Loading.svelte';

	/** Shows one Automation by id, fetching it once its latest state is no longer listed. */
	let { id, message, active = true, inChat = false, viewing = false, occurrence }: { id: string; message?: string; active?: boolean; inChat?: boolean; viewing?: boolean; occurrence?: number } = $props();

	const listed = $derived(automations().automations.find((automation) => automation.id === id));
	let fetched = $state.raw<Automation>();
	let failed = $state<string>();
	const automation = $derived(listed ?? fetched);

	$effect(() => {
		if (listed || !active) return;
		let stale = false;
		inspect(id).then((found) => !stale && ((fetched = found), (failed = undefined)), (error: Error) => !stale && (failed = error.message));
		return () => (stale = true);
	});
</script>

{#if automation}
	<AutomationCard {automation} {inChat} {viewing} {occurrence} />
{:else if failed}
	<p>{#if message}{message} · {/if}{failed}</p>
{:else}
	<Loading label="Loading {message ?? 'Automation'}…" />
{/if}

<style>
	p {
		margin: 0;
		color: var(--muted-fg);
		font-family: var(--font-ui);
		overflow-wrap: anywhere;
	}
</style>
