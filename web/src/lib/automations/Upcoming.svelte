<script lang="ts">
	import { preview, when, type Automation, type Schedule } from '#lib/automations.svelte.ts';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import { untrack } from 'svelte';

	/** The next times the Host says a schedule comes due, or why it can't be used. */
	let { automation, schedule = {} }: { automation: Automation; schedule?: Schedule } = $props();

	const asked = $derived(JSON.stringify(schedule));
	const { id, revision } = $derived(automation);
	let times = $state.raw<number[]>();
	let error = $state<string>();

	$effect(() => {
		void revision;
		const body = asked;
		let stale = false;
		const timer = setTimeout(() => {
			preview(id, body).then((found) => !stale && ((times = found), (error = undefined)), (caught: Error) => !stale && (error = caught.message));
		}, untrack(() => (times || error ? 250 : 0)));
		return () => {
			stale = true;
			clearTimeout(timer);
		};
	});
</script>

{#if error}
	<InlineWarning role="alert">{error}</InlineWarning>
{:else}
	{#each times as at (at)}<div><time datetime={new Date(at).toISOString()}>{when(at, automation.trigger.zone)}</time></div>{:else}…{/each}
{/if}
