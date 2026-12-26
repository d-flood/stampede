<script lang="ts">
	import { nameOf } from '#lib/assistants.svelte.ts';
	import { memoryView, settleSuggestion, type Suggestion } from '#lib/memory.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';

	let { suggestion, onsource, onchange }: { suggestion: Suggestion; onsource(id: string): void; onchange(): Promise<void> } = $props();

	const id = $props.id();
	let busy = $state<'accept' | 'keep'>();
	let error = $state<string>();

	async function settle(accept: boolean) {
		busy = accept ? 'accept' : 'keep';
		error = undefined;
		try {
			await settleSuggestion(suggestion, accept);
		} catch (caught) {
			error = (caught as Error).message;
		}
		await onchange();
		busy = undefined;
	}
</script>

<Card element="div" role="group" aria-labelledby="{id}-title">
	<div class="suggestion">
		<h4 id="{id}-title">A memory may be out of date</h4>
		<dl>
			<dt>{suggestion.pinned ? 'You pinned' : `${nameOf(memoryView.assistant)} knows`}</dt>
			<dd>{suggestion.content}</dd>
			<dt>Consolidation suggests</dt>
			<dd>{suggestion.suggested}</dd>
		</dl>
		<small>From <Button variant="link" title="Show where you said this" onclick={() => onsource(suggestion.source)}>{suggestion.label}</Button>. Nothing changes until you decide.</small>
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
		<div class="actions">
			<Button variant="primary" disabled={!!busy} busy={busy === 'accept'} onclick={() => settle(true)}>Use the suggestion</Button>
			<Button disabled={!!busy} busy={busy === 'keep'} onclick={() => settle(false)}>Keep it as it is</Button>
		</div>
	</div>
</Card>

<style>
	.suggestion {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
		overflow-wrap: anywhere;
	}

	h4,
	dl,
	dd {
		margin: 0;
	}

	h4 {
		font-size: var(--font-size-md);
	}

	dt,
	small {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	dd + dt {
		margin-top: var(--space-1);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
