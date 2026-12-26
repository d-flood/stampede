<script lang="ts">
	import { recallByMeaning, type Meaning } from '#lib/memory.svelte.ts';
	import { formatSize } from '#lib/size.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import ProgressLine from '#lib/ui/ProgressLine.svelte';

	let { meaning }: { meaning: Meaning } = $props();

	const id = $props.id();
	let busy = $state(false);
	let error = $state<string>();
	const { model } = $derived(meaning);
	const underway = $derived(meaning.state === 'downloading' || meaning.state === 'indexing');
	const percent = $derived(meaning.state === 'downloading' ? meaning.percent : meaning.state === 'indexing' ? Math.round((100 * meaning.done) / meaning.total) : undefined);

	async function choose(on: boolean) {
		busy = true;
		error = undefined;
		try {
			await recallByMeaning(on ? model.key : null);
		} catch (caught) {
			error = (caught as Error).message;
		}
		busy = false;
	}
</script>

<section aria-labelledby="{id}-title">
	<h3 id="{id}-title">Recall by meaning</h3>
	<p>Home can also find memories that say the same in other words. A small model on this Host does the matching, so nothing is sent to another service for it. It works best in English, and matching by shared words stays as it is.</p>
	<Card element="div">
		<div class="card">
			{#if meaning.state === 'unavailable'}<InlineWarning role="status">{meaning.reason} Home matches by shared words for now.</InlineWarning>
			{:else}
				<p class="status" role="status">
					{#if meaning.state === 'downloading'}Downloading the model… {meaning.percent}%
					{:else if meaning.state === 'indexing'}Reading memories… {meaning.done.toLocaleString()} of {meaning.total.toLocaleString()}
					{:else if meaning.state === 'ready'}On, covering {meaning.memories === 1 ? '1 memory' : `${meaning.memories.toLocaleString()} memories`}
					{:else}Off, and nothing is downloaded{/if}
				</p>
			{/if}
			<small><a href={model.page} target="_blank" rel="noopener noreferrer">{model.name}</a> by {model.author} · {formatSize(model.bytes)} · {model.license} license<br />Kept in <code>{model.folder}</code></small>
			{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
			<div class="actions">
				{#if meaning.state === 'off'}<Button disabled={busy} onclick={() => choose(true)}>Download and turn on</Button>
				{:else if underway}<Button disabled={busy} onclick={() => choose(false)}>Cancel</Button>
				{:else}
					{#if meaning.state === 'unavailable'}<Button variant="primary" disabled={busy} onclick={() => choose(true)}>Download again</Button>{/if}
					<Button disabled={busy} title="Removes the model from this Host. Memories stay." onclick={() => choose(false)}>Turn off and remove</Button>
				{/if}
			</div>
			<ProgressLine active={underway} {percent} />
		</div>
	</Card>
</section>

<style>
	section,
	.card {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-width: 0;
	}

	.card {
		position: relative;
		font-family: var(--font-ui);
		line-height: 1.5;
	}

	h3,
	p {
		margin: 0;
	}

	h3 {
		font-size: var(--font-size-md);
	}

	p,
	small {
		color: var(--muted-fg);
		line-height: 1.5;
	}

	.status {
		color: var(--color-fg);
	}

	small {
		font-size: var(--font-size-sm);
		overflow-wrap: anywhere;
	}

	a {
		color: var(--accent);
	}

	code {
		font-family: var(--font-mono);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
