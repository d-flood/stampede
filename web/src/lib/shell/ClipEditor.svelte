<script lang="ts">
	import { clips, deleteClip, reorderClips, saveClip } from '#lib/config.svelte.ts';
	import { form } from '#lib/form.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import { sortable } from '#lib/ui/sortable.ts';
	import DotsSixVertical from '~icons/ph/dots-six-vertical';
	import Plus from '~icons/ph/plus';

	let { draft = '', ondone }: { draft?: string; ondone?: () => void } = $props();
	const id = $props.id();

	let selected = $state('');
	let name = $state('');
	let text = $derived(draft);
	let saving = $state(false);
	let error = $state('');
	let saved = $state('');
	let confirming = $state(false);
	let deleting = $state(false);
	let deleteError = $state('');
	const busy = $derived(saving || deleting);
	const position = $derived(clips().findIndex((clip) => clip.name === selected));
	const phone = $derived(form() === 'phone');

	function choose(value: string) {
		selected = value;
		const clip = clips().find((clip) => clip.name === value);
		name = clip?.name ?? '';
		text = clip?.text ?? '';
		error = '';
		saved = '';
	}

	async function save() {
		saving = true;
		error = '';
		saved = '';
		try {
			await saveClip({ original: selected || undefined, name, text });
			if (ondone) return ondone();
			name = name.trim();
			selected = name;
			saved = 'Clip saved.';
		} catch (failure) {
			error = failure instanceof Error ? failure.message : 'Could not save clip.';
		} finally {
			saving = false;
		}
	}

	function move(offset: number) {
		const order = clips().map((clip) => clip.name);
		const destination = position + offset;
		if (position < 0 || destination < 0 || destination >= order.length) return;
		[order[position], order[destination]] = [order[destination], order[position]];
		void reorder(order);
	}

	async function reorder(order: string[]) {
		saving = true;
		error = '';
		saved = '';
		try {
			await reorderClips(order);
			saved = 'Clip order saved.';
		} catch (failure) {
			error = failure instanceof Error ? failure.message : 'Could not save clip order.';
		} finally {
			saving = false;
		}
	}

	async function remove() {
		deleting = true;
		deleteError = '';
		try {
			await deleteClip(selected);
			confirming = false;
			choose('');
		} catch (failure) {
			deleteError = failure instanceof Error ? failure.message : 'Could not delete clip.';
		} finally {
			deleting = false;
		}
	}
</script>

<div class="clip-editor">
	{#if !ondone}
		<div class="picker">
			{#if clips().length}
				<ol class="clips" aria-label="Clips" {@attach sortable({ onreorder: (order) => void reorder(order), handle: '.grip', get disabled() { return busy; } })}>
					{#each clips() as clip, index (clip.name)}
						<li class:open={selected === clip.name} data-sort-id={clip.name} data-sort-label={clip.name}>
							{#if !phone}<IconButton class="grip" label="Reorder {clip.name}" title="Drag to reorder" disabled={busy}><DotsSixVertical /></IconButton>{/if}
							<button class="item" aria-pressed={selected === clip.name} aria-labelledby="{id}-{index}-name" aria-describedby="{id}-{index}-text" disabled={busy} onclick={() => choose(clip.name)}>
								<span class="name"><span class="sigil" aria-hidden="true">;</span><span id="{id}-{index}-name">{clip.name}</span></span>
								<span class="detail" id="{id}-{index}-text">{clip.text.split('\n')[0]}</span>
							</button>
						</li>
					{/each}
				</ol>
			{/if}
			<div class="tools">
				<Button variant="link" disabled={busy} onclick={() => choose('')}><Plus /> New clip</Button>
				{#if selected}
					<div class="order" role="group" aria-label="Clip order">
						<Button variant="ghost" disabled={busy || position <= 0} onclick={() => move(-1)}>Move up</Button>
						<Button variant="ghost" disabled={busy || position === clips().length - 1} onclick={() => move(1)}>Move down</Button>
					</div>
				{/if}
			</div>
		</div>
	{/if}
	<fieldset disabled={busy}>
		<label for="clip-name">Clip name</label>
		<TextField id="clip-name" bind:value={name} required placeholder="e.g. verify" autocapitalize="off" autocomplete="off" spellcheck="false" aria-describedby="clip-name-help" oninput={() => (saved = '')} />
		<p id="clip-name-help">Type ;{name.trim() || 'name'} in any Composer to insert it.</p>
		<label for="clip-text">Clip text</label>
		<TextArea id="clip-text" bind:value={text} rows={6} oninput={() => (saved = '')} />
	</fieldset>
	{#if error}<p role="alert">{error}</p>{/if}
	<div class="actions">
		{#if selected}<Button variant="ghost" tone="danger" disabled={busy} onclick={() => { deleteError = ''; confirming = true; }}>Delete clip</Button>{/if}
		{#if saved}<span role="status">{saved}</span>{/if}
		{#if ondone}<Button variant="ghost" disabled={busy} onclick={ondone}>Cancel</Button>{/if}
		<Button variant="primary" disabled={busy || !name.trim() || !text.trim()} onclick={save}>{saving ? 'Saving…' : 'Save clip'}</Button>
	</div>
</div>

<Dialog bind:open={confirming} title="Delete clip?" description={`Delete “${selected}”?`}>
	{#if deleteError}<p role="alert">{deleteError}</p>{/if}
	{#snippet actions()}
		<Button disabled={deleting} onclick={() => (confirming = false)}>Cancel</Button>
		<Button variant="primary" tone="danger" disabled={deleting} onclick={remove}>{deleting ? 'Deleting…' : 'Delete'}</Button>
	{/snippet}
</Dialog>

<style>
	.clip-editor,
	fieldset {
		display: grid;
		gap: var(--space-2);
		min-width: 0;
	}

	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
	}

	.clip-editor {
		container-type: inline-size;
	}

	.picker {
		display: grid;
		gap: var(--space-2);
		margin-bottom: var(--space-2);
		padding-bottom: var(--space-4);
		border-bottom: var(--border-width) solid var(--border);
	}

	.clips {
		--grip: 1.75rem;
		margin: 0;
		padding: 0;
		list-style: none;
	}

	li {
		display: flex;
		align-items: stretch;
		border-radius: var(--radius-md);
	}

	li.open {
		background: var(--selected-bg);
		box-shadow: inset 0 0 0 var(--border-width) var(--selected-border);
	}

	@media (hover: hover) {
		li:not(.open):hover:has(.item:enabled) {
			background: var(--hover);
		}
	}

	li > :global(.grip) {
		box-sizing: border-box;
		align-self: center;
		width: var(--grip);
		margin-left: var(--space-1);
		opacity: 0.65;
		cursor: grab;
		transition:
			background var(--dur-fast),
			color var(--dur-fast),
			opacity var(--dur-fast);
	}

	li:hover > :global(.grip),
	li:focus-within > :global(.grip),
	li.open > :global(.grip) {
		color: var(--color-fg);
		opacity: 1;
	}

	.item {
		display: grid;
		flex: 1;
		gap: var(--space-1);
		min-width: 0;
		min-height: calc(var(--target-min) + var(--space-2));
		padding: var(--space-2) var(--space-3) var(--space-2) var(--space-1);
		border: none;
		border-radius: inherit;
		background: none;
		color: var(--color-fg);
		font: inherit;
		text-align: start;
		cursor: pointer;
	}

	.item:only-child {
		padding-left: var(--space-3);
	}

	.item:disabled {
		cursor: default;
	}

	.item:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-inset);
	}

	.name {
		font-weight: 600;
		line-height: 1.2;
	}

	.sigil {
		color: var(--muted-fg);
		font-weight: 400;
	}

	.detail {
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		line-height: 1.2;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.tools {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.picker .order {
		margin: 0 0 0 auto;
	}

	@container (min-width: 30rem) {
		fieldset {
			grid-template-columns: 9rem minmax(0, 1fr);
			align-items: center;
			column-gap: var(--space-4);
		}

		fieldset label {
			margin: 0;
		}

		fieldset p {
			grid-column: 2;
		}

		label[for='clip-text'] {
			align-self: start;
			margin-top: var(--space-2);
		}
	}

	label {
		margin-top: var(--space-2);
		font-size: var(--font-size-sm);
	}

	p {
		margin: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		overflow-wrap: anywhere;
	}

	[role='alert'] {
		color: var(--ansi-1);
	}

	.actions > :global(button.danger) {
		margin-right: auto;
	}

	.order,
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: flex-end;
		gap: var(--space-2);
		margin-top: var(--space-3);
	}
</style>
