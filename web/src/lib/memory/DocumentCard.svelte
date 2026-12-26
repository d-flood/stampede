<script lang="ts">
	import Source from '#lib/integrations/Source.svelte';
	import { nameOf } from '#lib/assistants.svelte.ts';
	import { decide, memoryView, roles, write, type Document, type Draft } from '#lib/memory.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';

	let { document, onsource, onchange }: { document: Document; onsource(id: string): void; onchange(): Promise<void> } = $props();

	const id = $props.id();
	const role = $derived(roles[document.role]);
	const assistant = $derived(memoryView.assistant);
	let draft = $state<Draft>();
	let busy = $state<'save' | 'adopt' | 'restore' | 'approve' | 'decline'>();
	let error = $state<string>();
	const conflict = $derived(!!draft && !busy && document.content !== draft.was);
	const version = $derived(document.proposal && `${document.proposal.id} ${document.revision}`);
	/** The comparison the user is reading, which they must leave themselves for one that came since. */
	let read = $state.raw<{ version: string; proposal: NonNullable<Document['proposal']>; revision: number }>();
	const latest = $derived(version ? { version, proposal: document.proposal!, revision: document.revision } : undefined);
	const reviewed = $derived(latest && (read ?? latest));
	const newer = $derived(!!reviewed && reviewed.version !== version);

	$effect(() => {
		if (!latest) read = undefined;
		else read ??= latest;
	});

	async function attempt(action: NonNullable<typeof busy>, work: () => Promise<void>) {
		if (busy) return;
		busy = action;
		error = undefined;
		try {
			await work();
			if (action === 'save') draft = undefined;
		} catch (caught) {
			error = (caught as Error).message;
		}
		await onchange();
		busy = undefined;
	}

	function save(event: SubmitEvent) {
		event.preventDefault();
		void attempt('save', () => write(assistant, document, draft!.text));
	}
</script>

<Card element="div" role="group" aria-labelledby="{id}-title">
	<div class="document">
		<header>
			<h4 id="{id}-title">{role.title}</h4>
			<code title={document.path}>{role.file}</code>
		</header>
		<p>{role.about}</p>
		{#if document.outside}
			{@const { text, diff } = document.outside}
			<InlineWarning>{role.file} was changed outside Stampede. {nameOf(assistant)} still uses the text you approved here.{text === undefined ? ' Stampede can’t read the file as text.' : ''}</InlineWarning>
			{#if diff}<Source label="Changes made to {role.file}" code={diff} path={role.file} diff />{/if}
			<div class="actions">
				{#if text !== undefined}<Button variant="primary" disabled={!!busy} busy={busy === 'adopt'} onclick={() => attempt('adopt', () => write(assistant, document, text))}>Use the changed file</Button>{/if}
				<Button disabled={!!busy} busy={busy === 'restore'} onclick={() => attempt('restore', () => write(assistant, document, document.content))}>Put my text back</Button>
			</div>
		{/if}
		{#if reviewed && !draft}
			<section aria-label="Proposed change">
				<h5>{nameOf(assistant)} proposes a change</h5>
				<p>{reviewed.proposal.reason} From <Button variant="link" onclick={() => onsource(reviewed.proposal.source)}>{reviewed.proposal.label}</Button></p>
				<Source label="Proposed changes to {role.file}" code={reviewed.proposal.diff} path={role.file} diff />
				{#if newer}<InlineWarning role="alert">This changed while you were reading. Review it again.</InlineWarning>{/if}
				<div class="actions">
					{#if newer}<Button variant="primary" onclick={() => (read = latest)}>Show the new version</Button>
					{:else}
						<Button variant="primary" disabled={!!busy || !!document.outside} busy={busy === 'approve'} onclick={() => attempt('approve', () => decide(reviewed.proposal.id, { action: 'approve', revision: reviewed.revision }))}>Approve</Button>
						<Button variant="ghost" tone="danger" disabled={!!busy} onclick={() => attempt('decline', () => decide(reviewed.proposal.id, { action: 'decline' }))}>Decline</Button>
					{/if}
				</div>
			</section>
		{/if}
		{#if draft}
			<form onsubmit={save}>
				{#if conflict}
					<InlineWarning role="alert">This changed elsewhere while you were editing. It now says:</InlineWarning>
					<Source label="{role.file} now" code={document.content || 'Nothing.'} path={role.file} />
				{/if}
				<label for="{id}-draft">Text</label>
				<TextArea id="{id}-draft" bind:value={draft.text} rows={8} maxlength={8000} readonly={!!busy} />
				<div class="actions">
					{#if conflict}
						<Button type="button" variant="primary" onclick={() => (draft!.was = document.content)}>Keep editing mine</Button>
						<Button type="button" onclick={() => (draft = undefined)}>Use the newer text</Button>
					{:else}
						<Button type="submit" variant="primary" disabled={!!busy || !!document.outside || draft.text === document.content} busy={busy === 'save'}>Save</Button>
						<Button type="button" variant="ghost" disabled={!!busy} onclick={() => ((draft = undefined), (error = undefined))}>Cancel</Button>
					{/if}
				</div>
			</form>
		{:else}
			{#if document.content}<Source label="Text of {role.file}" code={document.content} path={role.file} />{/if}
			{#if !document.outside}<div class="actions"><Button disabled={!!busy} onclick={() => (draft = { text: document.content, was: document.content })}>{document.content ? 'Edit' : 'Write'}</Button></div>{/if}
		{/if}
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	</div>
</Card>

<style>
	.document,
	section,
	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
	}

	header {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: var(--space-2);
	}

	h4,
	h5,
	p {
		margin: 0;
		overflow-wrap: anywhere;
	}

	h4,
	h5 {
		font-size: inherit;
		font-weight: 600;
	}

	h5 {
		font-weight: 500;
	}

	p,
	label,
	code {
		color: var(--muted-fg);
	}

	code {
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
	}

	form > :global(textarea) {
		max-height: 50vh;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
