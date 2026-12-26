<script lang="ts">
	import { nameOf } from '#lib/assistants.svelte.ts';
	import { ago } from '#lib/chat/sessions.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { change, memoryView, type Action, type Draft, type Fact } from '#lib/memory.svelte.ts';
	import { basename } from '#lib/paths.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import PencilSimple from '~icons/ph/pencil-simple';
	import PushPin from '~icons/ph/push-pin';
	import PushPinFill from '~icons/ph/push-pin-fill';
	import Trash from '~icons/ph/trash';

	/** `gone` keeps a memory that was forgotten while the user corrected it, so their `draft` isn't lost. */
	let { fact, gone = false, limit, draft = $bindable(), onsource, onchange }: { fact: Fact; gone?: boolean; limit: number; draft?: Draft; onsource(id: string): void; onchange(): Promise<void> } = $props();

	const id = $props.id();
	const who = $derived(nameOf(memoryView.assistant));
	const categories = { preference: 'Preference', person: 'Person', project: 'Project', fact: 'Fact' };
	let forgetting = $state(false);
	let busy = $state<Action['action']>();
	let error = $state<string>();
	const conflict = $derived(!!draft && !gone && !busy && fact.content !== draft.was);

	async function act(action: Action) {
		if (busy) return;
		busy = action.action;
		error = undefined;
		try {
			await change(fact.id, fact.revision, action);
			if (action.action === 'correct') draft = undefined;
		} catch (caught) {
			error = (caught as Error).message;
		}
		await onchange();
		busy = undefined;
	}

	function save(event: SubmitEvent) {
		event.preventDefault();
		void act({ action: 'correct', content: draft!.text });
	}
</script>

<div class="fact" role="group" aria-labelledby="{id}-text">
	<div class="line">
		<p id="{id}-text">{fact.content}</p>
		{#if !draft && !gone}
			<div class="tools">
				<IconButton label={fact.pinned ? 'Unpin' : 'Pin'} title={fact.pinned ? 'Unpin from core memory' : 'Pin to core memory'} pressed={fact.pinned} disabled={!!busy} onclick={() => act({ action: 'pin', pinned: !fact.pinned })}>{#if fact.pinned}<PushPinFill />{:else}<PushPin />{/if}</IconButton>
				<IconButton label="Correct" title="Correct" disabled={!!busy} onclick={() => ((draft = { text: fact.content, was: fact.content }), (forgetting = false))}><PencilSimple /></IconButton>
				<IconButton label="Forget…" title="Forget…" disabled={!!busy} onclick={() => (forgetting = true)}><Trash /></IconButton>
			</div>
		{/if}
	</div>
	<small>
		{categories[fact.category]}{fact.project ? ` about ${basename(fact.project.path, hostInfo())}` : ''} · {fact.origin === 'inferred' ? 'Guessed' : fact.earlier.length ? 'Corrected' : fact.origin === 'stated' ? 'Learned' : 'Saved'} {ago(fact.updatedAt)}{#each fact.sources as source, index (index)}{index ? ', ' : ' · From '}{#if source.gone}{source.label} (removed){:else}<Button variant="link" title="Show where you said this" onclick={() => onsource(source.id)}>{source.label}</Button>{/if}{/each}
	</small>
	{#each fact.earlier as { content, until } (until + content)}<small>Until {ago(until)}: “{content}”</small>{/each}
	{#if fact.project?.excluded}<small>{who} doesn’t get this while you exclude that Project.</small>
	{:else if fact.withheld}<small>{who} doesn’t get this, as it had read a Project you exclude when it guessed it.</small>{/if}
	{#if fact.origin === 'inferred' && !draft && !gone && !forgetting}
		<div class="guess"><span>{who} worked this out. Is it right?</span><Button size="sm" disabled={!!busy} busy={busy === 'confirm'} onclick={() => act({ action: 'confirm' })}>Confirm</Button></div>
	{/if}
	{#if draft}
		<form onsubmit={save}>
			{#if gone}<InlineWarning role="alert">This was forgotten elsewhere while you were correcting it. Copy your text if you still need it.</InlineWarning>
			{:else if conflict}<InlineWarning role="alert">This changed elsewhere while you were correcting it. It now says “{fact.content}”</InlineWarning>{/if}
			<label for="{id}-draft">Correction</label>
			<TextArea id="{id}-draft" bind:value={draft.text} rows={2} maxlength={limit} readonly={gone || !!busy} />
			<div class="actions">
				{#if gone}
					<Button type="button" onclick={() => (draft = undefined)}>Discard</Button>
				{:else if conflict}
					<Button type="button" variant="primary" onclick={() => (draft!.was = fact.content)}>Keep editing mine</Button>
					<Button type="button" onclick={() => (draft = undefined)}>Use the newer text</Button>
				{:else}
					<Button type="submit" variant="primary" disabled={!!busy || !draft.text.trim() || draft.text === fact.content} busy={busy === 'correct'}>Save</Button>
					<Button type="button" variant="ghost" disabled={!!busy} onclick={() => ((draft = undefined), (error = undefined))}>Cancel</Button>
				{/if}
			</div>
		</form>
	{:else if forgetting}
		<p class="muted">{who} will forget this, won’t bring it up by itself and won’t pick it up again from the same message. Open Sessions may still hold it until you start a new one, and {who} can learn it again if you say it another time. Your History, exports and other copies keep it.</p>
		<div class="actions">
			<Button variant="danger" disabled={!!busy} busy={busy === 'forget'} onclick={() => act({ action: 'forget' })}>Forget</Button>
			<Button variant="ghost" disabled={!!busy} onclick={() => (forgetting = false)}>Keep</Button>
		</div>
	{/if}
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
</div>

<style>
	.fact,
	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
		line-height: 1.5;
	}

	form {
		gap: var(--space-2);
		margin-top: var(--space-1);
	}

	.line {
		display: flex;
		align-items: flex-start;
		gap: var(--space-2);
	}

	p {
		flex: 1;
		min-width: 0;
		margin: 0;
		overflow-wrap: anywhere;
	}

	.guess {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
		color: var(--muted-fg);
	}

	.tools {
		display: flex;
		flex: none;
	}

	small,
	label,
	.muted {
		color: var(--muted-fg);
	}

	small {
		font-size: var(--font-size-sm);
		overflow-wrap: anywhere;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
