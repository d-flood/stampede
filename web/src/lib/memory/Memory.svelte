<script lang="ts">
	import { home, nameOf, revisions } from '#lib/assistants.svelte.ts';
	import { automations } from '#lib/automations.svelte.ts';
	import { rigs } from '#lib/config.svelte.ts';
	import { consolidation, exportMemory, known, meaning, memoryView, reconcile, type Consolidation, type Draft, type Fact, type Known } from '#lib/memory.svelte.ts';
	import ConsolidationCard from '#lib/memory/ConsolidationCard.svelte';
	import DocumentCard from '#lib/memory/DocumentCard.svelte';
	import FactRow from '#lib/memory/FactRow.svelte';
	import MeaningCard from '#lib/memory/MeaningCard.svelte';
	import SuggestionCard from '#lib/memory/SuggestionCard.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';

	let { onsource }: { onsource(id: string): void } = $props();

	let view = $state.raw<Known>();
	let consolidated = $state.raw<Consolidation>();
	let error = $state<string>();
	let busy = $state<'adopt' | 'restore'>();
	let drafts = $state<Record<string, { fact: Fact; draft: Draft } | undefined>>({});
	let requests = 0;
	const who = $derived(nameOf(memoryView.assistant));
	/** Only Home recalls by meaning. */
	const recalling = $derived(!memoryView.assistant || memoryView.assistant === home()?.id ? meaning() : undefined);
	const changes = $derived(revisions('taught', 'scopeRevision', 'consolidated'));
	const lost = $derived(Object.values(drafts).flatMap((edit) => (edit && !view?.facts.some(({ id }) => id === edit.fact.id) ? [edit.fact] : [])));
	const fact = $derived([...(view?.facts ?? []), ...lost].find(({ id }) => id === memoryView.id));
	const document = $derived(view?.documents.find(({ proposal }) => proposal && proposal.id === memoryView.id));
	const alone = $derived(!!fact || !!document);
	const documents = $derived(document ? [document] : fact ? [] : view?.documents ?? []);
	const suggestions = $derived((consolidated?.suggestions ?? []).filter(({ memory }) => !alone || memory === fact?.id));
	const facts = $derived(fact ? [fact] : document ? [] : [...lost, ...(view?.facts ?? [])]);
	const groups = $derived([
		{ title: 'Core memory', core: true, rows: facts.filter(({ core }) => core), empty: `Nothing yet. Ask ${who} to remember something.` },
		{ title: 'Long-term memory', core: false, rows: facts.filter(({ core }) => !core), empty: '' }
	].filter(({ rows, empty }) => rows.length || (empty && !alone)));

	async function load() {
		const request = ++requests;
		try {
			const [found, state] = await Promise.all([known(memoryView.assistant), consolidation(memoryView.assistant)]);
			if (request === requests) ((view = found), (consolidated = state), (error = undefined));
		} catch (caught) {
			if (request === requests) error = (caught as Error).message;
		}
	}

	$effect(() => {
		void changes;
		void rigs();
		void automations().paused;
		void load();
	});

	async function settle(adopt: boolean) {
		busy = adopt ? 'adopt' : 'restore';
		let failed: string | undefined;
		try {
			await reconcile(memoryView.assistant, view!.outside!.digest, view!.taught, adopt);
		} catch (caught) {
			failed = (caught as Error).message;
		}
		await load();
		error ??= failed;
		busy = undefined;
	}
</script>

<div class="view">
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	{#if view}
		{#if !alone}<p>{who} brings this to every Thread but Temporary ones, on any Rig, and other Chats never see it. No memory gives {who} permission to act or starts anything.</p>{/if}
		{#if (view.outside && !alone) || suggestions.length}
			<section aria-label="Needs review">
				<h3>Needs review</h3>
				{#each suggestions as suggestion (suggestion.memory)}<SuggestionCard {suggestion} {onsource} onchange={load} />{/each}
				{#if view.outside && !alone}
					{@const { changes } = view.outside}
					<Card element="div" role="group" aria-label="MEMORY.md">
						<div class="review">
							<InlineWarning><code title={view.path}>MEMORY.md</code> was changed outside Stampede. {who} still uses what is below.{changes ? '' : ' Stampede can’t read the file as text.'}</InlineWarning>
							{#if changes}
								<ul>
									{#each changes as change}
										<li>
											{#if change.kind === 'add'}Adds “{change.text}”{:else if change.kind === 'correct'}Changes “{change.from}” to “{change.text}”{:else}Forgets “{change.from}”{/if}
											{#if change.kind !== 'add' && change.now}<InlineWarning>It was also corrected here since, to “{change.now}”</InlineWarning>{/if}
										</li>
									{:else}
										<li>No memory changes, only how the file is laid out.</li>
									{/each}
								</ul>
							{/if}
							<div class="actions">
								{#if changes}<Button variant="primary" disabled={!!busy} busy={busy === 'adopt'} onclick={() => settle(true)}>Use the changed file</Button>{/if}
								<Button disabled={!!busy} busy={busy === 'restore'} onclick={() => settle(false)}>Put Stampede’s back</Button>
							</div>
						</div>
					</Card>
				{/if}
			</section>
		{/if}
		{#if documents.length}
			<section aria-label="Identity">
				<h3>Identity</h3>
				{#each documents as document (document.role)}<DocumentCard {document} {onsource} onchange={load} />{/each}
			</section>
		{/if}
		{#each groups as { title, core, rows, empty } (title)}
			<section aria-label={title}>
				<h3>{title}</h3>
				{#if core && !alone}<p>Pinned memories first, then the most important that fit. {view.used.toLocaleString()} of {view.limit.toLocaleString()} characters used.</p>
				{:else if !alone}<p>{who} recalls these when a message shares words{recalling?.state === 'ready' ? ' or meaning' : ''} with them, and can search them. Its guesses stay here until you confirm them.</p>{/if}
				{#if rows.length}
					<ul class="facts">
						{#each rows as fact (fact.id)}
							<li><FactRow {fact} gone={lost.includes(fact)} limit={view.factLimit} bind:draft={() => drafts[fact.id]?.draft, (draft) => (drafts[fact.id] = draft && { fact, draft })} {onsource} onchange={load} /></li>
						{/each}
					</ul>
				{:else}<p>{empty}</p>{/if}
			</section>
		{/each}
		{#if !alone && consolidated}<ConsolidationCard consolidation={consolidated} onchange={load} />{/if}
		{#if !alone && recalling}<MeaningCard meaning={recalling} />{/if}
		<div class="actions">
			{#if alone}<Button onclick={() => (memoryView.id = undefined)}>Show everything</Button>
			{:else}<Button onclick={() => exportMemory(memoryView.assistant)}>Export as Markdown</Button>{/if}
		</div>
	{:else if !error}
		<Loading label="Loading what {who} knows…" />
	{/if}
</div>

<style>
	.view {
		display: flex;
		flex: 1;
		flex-direction: column;
		gap: var(--space-6);
		min-height: 0;
		padding: var(--space-4) var(--space-6) var(--space-6);
		overflow-y: auto;
	}

	section,
	.review {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-width: 0;
	}

	.review {
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
	}

	ul {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		margin: 0;
		padding: 0;
		list-style: none;
		overflow-wrap: anywhere;
	}

	.facts {
		gap: var(--space-4);
	}

	h3,
	p {
		margin: 0;
	}

	h3 {
		font-size: var(--font-size-md);
	}

	p {
		color: var(--muted-fg);
		line-height: 1.5;
	}

	code {
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
