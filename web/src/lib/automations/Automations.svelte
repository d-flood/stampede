<script lang="ts">
	import { automations, automationsView, earlier, pauseAll, running, type Automation } from '#lib/automations.svelte.ts';
	import AutomationCard from '#lib/automations/AutomationCard.svelte';
	import AutomationItem from '#lib/automations/AutomationItem.svelte';
	import Button from '#lib/ui/Button.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';

	let { visible = true }: { visible?: boolean } = $props();

	const id = $props.id();
	const listed = $derived(automations().automations);
	const inFlight = $derived(listed.filter(running).length);
	const finished = $derived(listed.filter(({ status }) => status === 'finished' || status === 'cancelled'));
	const held = $derived(new Set(listed.filter(({ undelivered }) => undelivered?.some(({ dismissed }) => !dismissed)).map(({ id }) => id)));
	const settled = $derived(listed.filter(({ id }) => !held.has(id)));
	const groups = $derived([
		{ title: 'Not delivered', rows: listed.filter(({ id }) => held.has(id)) },
		{ title: 'Needs approval', rows: settled.filter(({ status }) => status === 'proposed') },
		{ title: 'Upcoming', rows: settled.filter(({ status }) => status === 'scheduled' || status === 'paused') },
		{ title: 'Finished', rows: finished.filter(({ id }) => !held.has(id)) }
	].filter(({ rows }) => rows.length));

	let error = $state<string>();
	let pages = $state.raw<{ items: Automation[]; next?: string }>();
	const older = $derived((pages?.items ?? []).filter(({ id }) => !listed.some((automation) => automation.id === id)));
	/** One listed page of finished Automations is full, so more may follow it. */
	const more = $derived(pages ? pages.next : finished.length >= 20);

	async function attempt(action: () => Promise<void>) {
		error = undefined;
		try {
			await action();
		} catch (caught) {
			error = (caught as Error).message;
		}
	}

	const load = () => attempt(async () => {
		const oldest = finished.at(-1)!;
		const page = await earlier(pages?.next ?? `${oldest.updatedAt}:${oldest.id}`);
		pages = { items: [...(pages?.items ?? []), ...page.items], next: page.next };
	});

	const chosen = $derived(automationsView.id);
	const unlisted = $derived(chosen && ![...listed, ...older].some((automation) => automation.id === chosen) ? chosen : undefined);

	function reveal(automation: string) {
		return (node: HTMLElement) => {
			if (automation === chosen) node.scrollIntoView({ block: 'nearest' });
		};
	}
</script>

{#snippet rows(automations: Automation[])}
	<ul>
		{#each automations as automation (automation.id)}
			<li class:chosen={automation.id === chosen} {@attach reveal(automation.id)}><AutomationCard {automation} viewing={visible} occurrence={automation.id === chosen ? automationsView.occurrence : undefined} /></li>
		{/each}
	</ul>
{/snippet}

<div class="view">
	<div class="pause">
		<div>
			<label for="{id}-pause">Pause all Automations</label>
			<p id="{id}-paused">{#if inFlight}{inFlight} already in progress may still finish. {/if}Nothing new starts on this Host while paused.</p>
		</div>
		<Toggle id="{id}-pause" aria-describedby="{id}-paused" bind:checked={() => automations().paused, (paused) => attempt(() => pauseAll(paused))} />
	</div>
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	{#if unlisted}
		<ul><li class="chosen"><AutomationItem id={unlisted} viewing={visible} occurrence={automationsView.occurrence} /></li></ul>
	{/if}
	{#each groups as { title, rows: group } (title)}
		<section aria-label={title}>
			<h3>{title}</h3>
			{@render rows(group)}
			{#if title === 'Finished'}
				{#if older.length}{@render rows(older)}{/if}
				{#if more}<Button variant="ghost" onclick={load}>Show earlier</Button>{/if}
			{/if}
		</section>
	{:else}
		{#if !unlisted}<p>No Automations yet. Ask a Chat in a Project to remind you of something at a time, again and again or when something happens in Stampede, or Home to brief you on what changed, use one of its integrations or run a program then, and it will propose one for you to approve.</p>{/if}
	{/each}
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

	.pause {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-4);
	}

	.pause > div {
		min-width: 0;
	}

	label {
		font-weight: 500;
	}

	p {
		color: var(--muted-fg);
		line-height: 1.5;
	}

	section,
	ul {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		margin: 0;
		padding: 0;
		list-style: none;
	}

	h3,
	p {
		margin: 0;
	}

	h3 {
		font-size: var(--font-size-md);
	}

	.chosen {
		border-radius: var(--radius-lg);
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}
</style>
