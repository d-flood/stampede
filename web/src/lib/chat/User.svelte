<script lang="ts">
	import SentAt from '#lib/chat/SentAt.svelte';
	import Text from '#lib/chat/Text.svelte';
	import type { Item } from '#lib/device.svelte.ts';
	import ArrowCounterClockwise from '~icons/ph/arrow-counter-clockwise';
	import ArrowsSplit from '~icons/ph/arrows-split';
	import ClockCounterClockwise from '~icons/ph/clock-counter-clockwise';
	import LinkSimple from '~icons/ph/link-simple';
	import DotsThree from '~icons/ph/dots-three-bold';
	import Caret from '#lib/ui/Caret.svelte';
	import ImageBroken from '~icons/ph/image-broken';
	import Menu from '#lib/ui/Menu.svelte';
	import MediaViewer, { viewInApp } from '#lib/chat/MediaViewer.svelte';

	let { item, continued, first, index, number, at, onrewind, onrestore, onfork }: { item: Extract<Item, { kind: 'user' }>; /** The title of the Session this Chat continues. */ continued?: string; first: boolean; index: number; number: number; /** When it was sent, while that shows. */ at?: number; onrewind?(index: number): void; onrestore?(index: number): void; onfork?(index: number): void } = $props();

	const lines = $derived(item.text.split('\n'));
	let viewing = $state(false);
	let viewed = $state(0);
	const actions = $derived([
		...(onrewind ? [{ label: 'Rewind…', icon: ArrowCounterClockwise, onselect: () => onrewind(index) }] : []),
		...(onrestore ? [{ label: 'Restore files…', icon: ClockCounterClockwise, onselect: () => onrestore(index) }] : []),
		...(onfork ? [{ label: 'Fork from here', icon: ArrowsSplit, onselect: () => onfork(index) }] : [])
	]);

	const markdown = (text: string) => ({ kind: 'text', text, streaming: false, phase: 'final' }) as const;
</script>

{#snippet more()}
	{#if actions.length}
		<Menu items={actions}>
			{#snippet trigger(props)}
				<button {...props} class="more" aria-label="Actions for message {number}"><DotsThree aria-hidden="true" /></button>
			{/snippet}
		</Menu>
	{/if}
{/snippet}

<section class="message" aria-label="User message {number}">
	{#if item.text}
		<div class="row">
			{#if at}<div class="sent"><SentAt {at} /></div>{/if}
			<div class="bubble">
				{#if item.template === 'continued'}
					{@const typed = item.text.slice('/continued'.length).trim()}
					<div class="user continued">
						<p class="origin"><ClockCounterClockwise aria-hidden="true" /><span>Continued from <span class="source">{continued || 'an earlier Session'}</span></span></p>
						{#if typed}<Text item={markdown(typed)} />{/if}
					</div>
				{:else if item.template === 'directed' || item.template === 'summary'}
					{@const [head, ...typed] = lines}
					{@const detail = head.slice(item.template.length + 2)}
					<div class="user continued">
						<p class="origin"><LinkSimple aria-hidden="true" />{#if item.template === 'directed'}<span>From <span class="source">{detail}</span></span>{:else}<span>Asked once {detail === '1' ? 'its Linked Chat' : `all ${detail} Linked Chats`} settled</span>{/if}</p>
						<Text item={markdown(typed.join('\n'))} />
					</div>
				{:else if lines.length > 12}
					<details class="user">
						<summary>
							<span class="preview">{lines.filter((line) => line.trim()).slice(0, 3).join('\n')}</span>
							<span class="label">{#if first}First prompt · {/if}<span class="expand">Show more</span><span class="collapse">Show less</span> · {lines.length} lines</span>
							<Caret />
						</summary>
						<div class="body"><Text item={markdown(item.text)} /></div>
					</details>
				{:else if item.template}
					<div class="user templated"><span class="template">/{item.template}</span>{' '}<Text item={markdown(item.text.slice(item.template.length + 1))} /></div>
				{:else}
					<div class="user"><Text item={markdown(item.text)} /></div>
				{/if}
				{@render more()}
			</div>
		</div>
	{/if}

	{#if item.images}
		<div class="row">
			{#if at && !item.text}<div class="sent"><SentAt {at} /></div>{/if}
			<div class="images" aria-label="Attached images">
				{#if !item.text}{@render more()}{/if}
				<span class="label">{item.images} image{item.images === 1 ? '' : 's'}</span>
				{#each item.imageUrls ?? [] as url, index}
					{@const src = url}
					<a href={src} target="_blank" rel="noreferrer" aria-label="Open attached image {index + 1}" onclick={(event) => { viewed = index; viewing = viewInApp(event); }}>
						<img {src} alt="Attached image {index + 1}" loading="lazy" />
					</a>
				{/each}
				{#if item.imageUrls?.[viewed]}
					<MediaViewer bind:open={viewing} src={item.imageUrls[viewed]} title="Attached image {viewed + 1}" />
				{/if}
				{#each { length: item.images - (item.imageUrls?.length ?? 0) }}
					<div class="unavailable"><ImageBroken aria-hidden="true" />Image unavailable</div>
				{/each}
			</div>
		</div>
	{/if}

</section>

<style>
	.message { display: flex; flex-direction: column; gap: var(--space-2); min-width: 0; }
	.row { display: flex; align-items: flex-end; justify-content: flex-end; min-width: 0; }
	.sent { flex: 1; min-width: 0; margin-right: calc(12px + var(--space-2)); text-align: right; }
	.bubble { position: relative; flex: none; width: fit-content; max-width: 70%; }
	@media (pointer: fine) {
		.bubble { max-width: calc(100% * 5 / 6); }
	}
	.more { position: absolute; bottom: 0; left: 0; display: grid; place-items: center; width: 24px; height: 24px; padding: 0; border: var(--border-width) solid var(--border); border-radius: 50%; background: var(--surface-1); color: var(--muted-fg); font-size: var(--font-size-sm); cursor: pointer; transform: translate(-50%, 50%); }
	.more::before { content: ''; position: absolute; inset: calc((24px - var(--target-min)) / 2); border-radius: 50%; }
	.more:hover, .more[aria-expanded='true'] { background: var(--hover); color: var(--color-fg); }
	.more:focus-visible { outline: var(--focus-ring); outline-offset: var(--focus-offset); }
	@media (hover: hover) {
		.more { opacity: 0; transition: opacity var(--dur-med) var(--ease-out); }
		.message:hover .more, .message:focus-within .more, .more[aria-expanded='true'] { opacity: 1; }
	}
	@media (hover: none) {
		.more { width: 20px; height: 20px; font-size: 12px; }
		.more::before { inset: calc((20px - var(--target-min)) / 2); }
	}
	.user {
		padding: var(--space-3) var(--space-4);
		border: var(--border-width) solid transparent;
		border-radius: var(--radius-lg);
		background: var(--surface-1);
	}

	.user :global(.text) {
		font-family: var(--font-ui);
		text-wrap: pretty;
	}

	.user :global(.text :not(pre) > code) {
		background: var(--surface-3);
	}

	.user, .images {
		outline: calc(2 * var(--border-width)) solid transparent;
		outline-offset: var(--focus-offset);
		transition: outline-color var(--dur-med);
	}

	:global([data-jumped]) .user, :global([data-jumped]) .images {
		outline-color: var(--accent);
	}

	summary {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		min-height: var(--target-min);
		align-items: center;
		gap: var(--space-2);
		list-style: none;
		cursor: pointer;
		font-size: var(--font-size-chat-sm);
	}

	summary::-webkit-details-marker {
		display: none;
	}

	details[open] .preview, details[open] .expand, details:not([open]) .collapse {
		display: none;
	}

	.preview {
		grid-column: 1 / -1;
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 3;
		line-clamp: 3;
		overflow: hidden;
		overflow-wrap: anywhere;
		white-space: pre-line;
		font-family: var(--font-ui);
		font-size: var(--font-size-chat);
	}

	.label {
		color: var(--muted-fg);
	}

	.continued {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.origin {
		display: flex;
		align-items: baseline;
		gap: var(--space-2);
		margin: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.origin :global(svg) {
		flex: none;
		align-self: center;
	}

	.continued:has(:global(.text)) .origin {
		padding-bottom: var(--space-2);
		border-bottom: var(--border-width) solid var(--border);
	}

	.source {
		color: var(--color-fg);
		font-weight: 600;
		overflow-wrap: anywhere;
	}

	.templated {
		display: flow-root;
	}

	.template {
		float: left;
		margin-right: 1ch;
		font-family: var(--font-mono);
		font-weight: 600;
	}

	.images {
		position: relative;
		display: flex;
		flex-direction: column;
		align-items: flex-end;
		flex: none;
		gap: var(--space-2);
		max-width: 85%;
	}

	.images a {
		display: block;
		max-width: 100%;
	}

	.images img {
		display: block;
		max-width: 100%;
		max-height: min(24rem, 50dvh);
		border-radius: var(--radius-md);
		object-fit: contain;
	}

	.unavailable {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: var(--space-2);
		width: calc(var(--space-6) * 8);
		max-width: 100%;
		aspect-ratio: 4 / 3;
		padding: var(--space-2);
		text-align: center;
		border: var(--border-width) dashed var(--border-strong);
		border-radius: var(--radius-md);
		background: var(--surface-1);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.unavailable :global(svg) {
		font-size: var(--font-size-xl);
	}

	.body {
		padding-top: var(--space-3);
	}
</style>
