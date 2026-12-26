<script lang="ts">
	import { when, type Place } from '#lib/automations.svelte.ts';
	import Destination from '#lib/automations/Destination.svelte';
	import { losses, retire, type Dependent, type Losses, type Retiring } from '#lib/automations/retire.ts';
	import { repeats } from '#lib/automations/schedule.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename } from '#lib/paths.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';

	/** Shows what ends and what stays before a Thread is removed or an Assistant turned off. */
	let { open = $bindable(false), retiring, name }: { open?: boolean; retiring: Retiring; name: string } = $props();

	const id = $props.id();
	const removing = $derived(retiring.kind === 'thread');
	let found = $state.raw<Losses>();
	let choices = $state<Record<string, { paused: boolean; to?: Place }>>({});
	let busy = $state(false);
	let error = $state('');

	$effect(() => {
		void look();
	});

	async function look() {
		try {
			const next = await losses(retiring);
			choices = Object.fromEntries(next.automations.filter(({ redirectable }) => redirectable).map(({ id }) => [id, choices[id] ?? { paused: true }]));
			found = next;
		} catch (caught) {
			found = undefined;
			error = (caught as Error).message;
		}
	}

	async function decide() {
		busy = true;
		error = '';
		try {
			await retire(retiring, found!.token, Object.fromEntries(Object.entries(choices).filter(([, { paused }]) => !paused).map(([id, { to }]) => [id, to ?? null])));
			open = false;
		} catch (caught) {
			error = (caught as Error).message;
			await look();
		} finally {
			busy = false;
		}
	}

	const count = (many: number, one: string, more = `${one}s`) => `${many} ${many === 1 ? one : more}`;

	const ends = $derived(found && [
		...found.chats.map(({ title, working, queued }) => `${removing ? 'Its Chat' : `“${title}”`} closes${working ? ' and stops what it’s doing' : ''}${queued ? `. ${count(queued, 'queued message')} won’t be sent` : ''}.`),
		...found.linked.filter(({ cancelled }) => cancelled).map(({ title }) => `The Linked Chat “${title}” won’t start.`),
		...found.directions.map(({ text, to }) => `“${to}” won’t get the message “${text}”`),
		...(found.summaries ? [`${count(found.summaries, 'summary', 'summaries')} you asked for won’t be written.`] : []),
		...(found.consolidates ? ['Memory consolidation pauses.'] : [])
	]);
	const stays = $derived(found && [
		...found.linked.filter(({ cancelled }) => !cancelled).map(({ title, path, open }) => `“${title}” ${open ? 'carries on' : 'stays'} in ${basename(path, hostInfo())}, and only you direct it.`),
		...(removing
			? found.facts ? [`${count(found.facts, 'memory', 'memories')} from this Thread ${found.facts === 1 ? 'stays' : 'stay'}, with its name but no link to it.`] : []
			: [`Its Threads, integrations and ${found.facts ? count(found.facts, 'memory', 'memories') : 'instructions'} stay for when you turn it on again.`])
	]);

	function outcome({ effect, status }: Dependent) {
		if (effect === 'pauses') return removing ? 'It pauses, as it can’t go on without this Thread.' : 'It pauses until you resume it.';
		if (effect === 'stops') return 'It’s under way, and stops before it acts.';
		if (effect === 'finishes') return 'It already acted, so that can’t be taken back. Nothing new starts.';
		return status === 'proposed' ? `It still needs approval, which it can’t get ${removing ? 'without this Thread' : `while ${name} is off`}.` : 'It stays paused.';
	}
</script>

<Dialog bind:open title={removing ? `Remove “${name}”?` : `Turn ${name} off?`}>
	<div class="body">
		<p>{removing ? 'You can’t bring a removed Thread back.' : 'It does nothing until you turn it on again.'} The Agent’s own record of the conversation{removing ? '' : 's'} and your History aren’t erased.</p>
		{#if found}
			{#if ends!.length}
				<section aria-labelledby="{id}-ends">
					<h3 id="{id}-ends">What ends</h3>
					<ul>{#each ends! as line, index (index)}<li>{line}</li>{/each}</ul>
				</section>
			{/if}
			{#if found.automations.length}
				<section aria-labelledby="{id}-automations">
					<h3 id="{id}-automations">Automations</h3>
					<ul>
						{#each found.automations as automation (automation.id)}
							{@const { trigger, label, redirectable } = automation}
							{@const choice = choices[automation.id]}
							<li class="automation" aria-label={label}>
								<strong>{label}</strong>
								<small>{trigger.kind === 'once' ? when(trigger.at, trigger.zone) : repeats(trigger)}</small>
								{#if redirectable && choice}
									<Destination label="From now on" automation={automation.id} devices quietly="Pause it" without={retiring.id} bind:quiet={choice.paused} bind:to={choice.to} />
								{:else}
									<span>{outcome(automation)}</span>
								{/if}
							</li>
						{/each}
					</ul>
				</section>
			{/if}
			{#if stays!.length}
				<section aria-labelledby="{id}-stays">
					<h3 id="{id}-stays">What stays</h3>
					<ul>{#each stays! as line, index (index)}<li>{line}</li>{/each}</ul>
				</section>
			{/if}
		{:else if !error}
			<Loading label="Looking for what depends on it…" />
		{/if}
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	</div>
	{#snippet actions()}
		<Button onclick={() => (open = false)}>Cancel</Button>
		<Button variant="primary" tone={removing ? 'danger' : undefined} disabled={!found || busy} {busy} onclick={decide}>{removing ? 'Remove Thread' : 'Turn off'}</Button>
	{/snippet}
</Dialog>

<style>
	.body,
	section,
	ul,
	li {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.body {
		gap: var(--space-4);
		line-height: 1.5;
		overflow-wrap: anywhere;
	}

	section,
	ul {
		gap: var(--space-2);
	}

	li {
		gap: var(--space-1);
		color: var(--muted-fg);
	}

	.automation + .automation {
		margin-top: var(--space-2);
	}

	p,
	h3,
	ul {
		margin: 0;
		padding: 0;
		list-style: none;
	}

	h3 {
		font-size: inherit;
		font-weight: 600;
	}

	strong {
		color: var(--color-fg);
		font-weight: 500;
	}

	small {
		font-size: var(--font-size-sm);
	}
</style>
