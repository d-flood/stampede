<script lang="ts">
	import { nameOf, revisions } from '#lib/assistants.svelte.ts';
	import { integrations, integrationsView, type Integration } from '#lib/integrations.svelte.ts';
	import IntegrationCard from '#lib/integrations/IntegrationCard.svelte';
	import KeptSecrets from '#lib/integrations/KeptSecrets.svelte';
	import Button from '#lib/ui/Button.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';

	let { onrun }: { onrun(terminalId: string): void } = $props();

	let listed = $state.raw<Integration[]>();
	let error = $state<string>();
	const changes = $derived(revisions('integrated'));
	const who = $derived(nameOf(integrationsView.assistant));
	const asked = $derived(listed?.filter(({ id }) => id === integrationsView.id) ?? []);
	const shown = $derived(asked.length ? asked : listed ?? []);
	const groups = $derived([
		{ title: 'Needs review', pending: true, rows: shown.filter(({ pending }) => pending) },
		{ title: 'MCP servers', pending: false, rows: shown.filter(({ active }) => active?.kind === 'server') },
		{ title: 'Skills', pending: false, rows: shown.filter(({ active }) => active?.kind === 'skill') },
		{ title: 'Scripts', pending: false, rows: shown.filter(({ active }) => active?.kind === 'script') }
	].filter(({ rows }) => rows.length));
	const removed = $derived(shown.flatMap(({ id, kept }) => (kept ? [{ id, kept }] : [])));

	$effect(() => {
		void changes;
		let stale = false;
		integrations(integrationsView.assistant).then((found) => !stale && ((listed = found), (error = undefined)), (caught: Error) => !stale && (error = caught.message));
		return () => (stale = true);
	});

	const twin = ({ id, pending }: Integration) => !!listed?.some((other) => other.id !== id && other.active && other.active.name.toLowerCase() === pending?.name.toLowerCase());
</script>

<div class="view">
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	{#if listed}
		{#each groups as { title, pending, rows } (title)}
			<section aria-label={title}>
				<h3>{title}</h3>
				<ul>
					{#each rows as integration (integration.id)}
						<li><IntegrationCard integrationId={integration.id} name={(pending ? integration.pending : integration.active)!.name} {pending} twin={pending && twin(integration)} {onrun} /></li>
					{/each}
				</ul>
			</section>
		{:else}
			{#if !removed.length}<p>No integrations yet. Ask {who} to connect to an MCP server or to keep a procedure as a skill or script{integrationsView.assistant && who !== 'Home' ? '' : ', or ask any Chat to propose one for Home'}, and it waits here for your review.</p>{/if}
		{/each}
		{#if removed.length}
			<section aria-label="Removed">
				<h3>Removed</h3>
				<ul>
					{#each removed as { id, kept } (id)}<li><KeptSecrets integrationId={id} {kept} /></li>{/each}
				</ul>
			</section>
		{/if}
		{#if shown.length < listed.length}<div><Button onclick={() => (integrationsView.id = undefined)}>Show all integrations</Button></div>{/if}
	{:else if !error}
		<Loading label="Loading integrations…" />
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

	p {
		color: var(--muted-fg);
		line-height: 1.5;
	}
</style>
