<script lang="ts">
	import { destinations, keeperOf, type Place, type Target } from '#lib/automations.svelte.ts';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Select from '#lib/ui/Select.svelte';

	/** Chooses among the conversations the Host says an Automation can reach, except the Thread `without`, with `devices` a plain notification, and with `quiet` nowhere at all, which `quietly` puts into words. */
	let { label, automation, current, devices = false, to = $bindable(), quiet = $bindable(), quietly = 'Only its history here', without }: { label: string; automation: string; current?: Target; devices?: boolean; to?: Place; quiet?: boolean; quietly?: string; without?: string } = $props();

	const id = $props.id();
	const key = ({ kind, id }: Place) => `${kind}:${id}`;
	let options = $state.raw<Target[]>();
	let error = $state<string>();

	$effect(() => {
		let stale = false;
		destinations(automation).then((found) => !stale && (options = found.filter(({ id }) => id !== without)), (caught: Error) => !stale && (error = caught.message));
		return () => (stale = true);
	});

	const threads = $derived(options?.filter(({ kind }) => kind === 'thread') ?? []);
	const groups = $derived([
		{ name: 'Chats in this Project', places: options?.filter(({ kind }) => kind === 'chat') ?? [] },
		{ name: threads.length ? `${keeperOf(threads[0].id)}’s Threads` : '', places: threads }
	].filter(({ places }) => places.length));
	/** A Chat reopened from History has another id but the same Session. */
	const same = $derived(current && options?.find((option) => key(option) === key(current) || (!!option.session && option.session.sessionId === current.session?.sessionId)));
	const missing = $derived(same ? undefined : current);
	const value = $derived(quiet ? 'quiet' : !to ? '' : same && current && key(to) === key(current) ? key(same) : key(to));

	function choose(value: string) {
		const chosen = [...(options ?? []), ...(current ? [current] : [])].find((option) => key(option) === value);
		if (quiet !== undefined) quiet = value === 'quiet';
		to = chosen && { kind: chosen.kind, id: chosen.id };
	}
</script>

<div class="field">
	<label for={id}>{label}</label>
	<Select {id} bind:value={() => value, choose}>
		{#if quiet !== undefined}<option value="quiet">{quietly}</option>{/if}
		{#if devices}<option value="">My Devices</option>
		{:else}<option value="" disabled>{options && !groups.length ? 'No open Chat or Thread' : 'Choose a Chat or Thread'}</option>{/if}
		{#if missing}<option value={key(missing)}>{missing.title}{options ? ' (unavailable)' : ''}</option>{/if}
		{#each groups as { name, places } (name)}
			<optgroup label={name}>
				{#each places as place (key(place))}<option value={key(place)}>{place.title}</option>{/each}
			</optgroup>
		{/each}
	</Select>
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
</div>

<style>
	.field {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
	}

	label {
		color: var(--muted-fg);
	}
</style>
