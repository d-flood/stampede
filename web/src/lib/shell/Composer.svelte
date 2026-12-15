<script lang="ts">
	import { form } from '#lib/form.ts';
	import ClipEditor from '#lib/shell/ClipEditor.svelte';
	import ClipMenu from '#lib/shell/ClipMenu.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import { tick, type Snippet } from 'svelte';
	import BookmarkSimple from '~icons/ph/bookmark-simple';

	type Props = {
		id: string;
		disabled?: boolean;
		focused?: boolean;
		placeholder?: string;
		draft?: string;
		code?: boolean | ((text: string) => boolean);
		history?: string[];
		/** Returns how many leading characters to mark as a recognized command. */
		mark?: (text: string) => number;
		menu?: Snippet<[text: string, replace: (text: string, caret?: number) => void, caret: number]>;
		onkeydown?: (event: KeyboardEvent) => void;
		onpaste?: (event: ClipboardEvent) => void;
		onsend?(text: string, enter: boolean): boolean;
		/** Replaces Insert and Send, and boxes the Composer in a Chat's column. */
		actions?: Snippet<[text: string, clear: () => void]>;
		border?: Snippet<[text: string]>;
		footer?: Snippet;
		card?: HTMLElement;
		/** Offers Clips as the user types `;`. */
		clips?: boolean;
		/** Keeps a boxed Composer to one line, with its actions beside the text. */
		line?: boolean;
	};

	let { id, disabled = false, focused = false, placeholder, draft, code = false, history = [], mark, onsend, actions, border, footer, card = $bindable(), clips = true, line = false, menu, onkeydown, onpaste }: Props = $props();

	const key = $derived(`composer:${id}`);
	let text = $derived(localStorage.getItem(key) ?? draft ?? '');
	let box: HTMLTextAreaElement;
	let caret = $state(0);
	const coded = $derived(typeof code === 'function' ? code(text) : code);
	const marked = $derived(coded ? 0 : (mark?.(text) ?? 0));
	let mirror = $state<HTMLDivElement>();
	let clipMenu = $state<ClipMenu>();
	let clipping = $state(false);
	const phone = $derived(form() === 'phone');

	function keep() {
		if (text || draft) localStorage.setItem(key, text);
		else localStorage.removeItem(key);
	}

	export function clear() {
		text = '';
		keep();
		box.focus();
	}

	function submit(enter: boolean) {
		if (onsend?.(text, enter)) clear();
	}

	function keydown(event: KeyboardEvent) {
		if (event.isComposing) return;
		clipMenu?.key(event);
		if (!event.defaultPrevented) onkeydown?.(event);
		if (!event.defaultPrevented) recall(event);
		if (event.defaultPrevented || (phone && !line) || event.key !== 'Enter' || (event.shiftKey && !line)) return;
		event.preventDefault();
		if (!disabled && (text || actions)) submit(true);
	}

	function recall(event: KeyboardEvent) {
		const up = event.key === 'ArrowUp';
		if ((!up && event.key !== 'ArrowDown') || event.shiftKey || event.altKey || event.ctrlKey || event.metaKey) return;
		const at = text ? history.lastIndexOf(text) : history.length;
		const next = at + (up ? -1 : 1);
		const edge = !(up ? text.slice(0, box.selectionStart) : text.slice(box.selectionEnd)).includes('\n');
		if (at < 0 || next < 0 || next > history.length || !edge) return;
		event.preventDefault();
		replace(history[next] ?? '', up ? 0 : undefined);
	}

	function track(event: { currentTarget: HTMLTextAreaElement }) {
		caret = event.currentTarget.selectionStart;
	}

	async function replace(next: string, at = next.length) {
		text = next;
		keep();
		box.focus();
		await tick();
		box.setSelectionRange(at, at);
		caret = at;
	}

	/** Inserts at the caret; a block gets blank lines around it so Markdown keeps it apart. */
	export function insert(value: string, block = false) {
		const [start, before, after] = [box.selectionStart, text.slice(0, box.selectionStart), text.slice(box.selectionEnd)];
		const gap = (side: string, breaks: number) => (side ? '\n'.repeat(Math.max(0, 2 - breaks)) : '');
		const lead = block ? gap(before, /\n*$/.exec(before)![0].length) : start && !/\s/.test(text[start - 1]) ? ' ' : '';
		const tail = block ? gap(after, /^\n*/.exec(after)![0].length) : '';
		replace(before + lead + value + tail + after, start + lead.length + value.length);
	}

	export function focus() {
		box.focus();
	}

	export function saveAsClip() {
		clipping = true;
	}

	export function prepend(lines: string[]) {
		text = [...lines, text].filter(Boolean).join('\n\n');
		keep();
	}
</script>

{#snippet editor()}
	<textarea
		{@attach (element) => { if (focused && !phone) element.focus(); }}
		bind:this={box}
		bind:value={text}
		oninput={(event) => { keep(); track(event); }}
		onkeydown={keydown}
		onkeyup={track}
		onpointerup={track}
		onfocus={track}
		onscroll={() => mirror && (mirror.scrollTop = box.scrollTop)}
		{onpaste}
		aria-label="Composer"
		class:code={coded}
		{placeholder}
		rows={actions ? 1 : 3}
		autocorrect={coded ? 'off' : 'on'}
		autocapitalize={coded ? 'off' : 'sentences'}
		spellcheck={!coded}
	></textarea>
	{#if marked}
		<!-- Trails a space so a final newline still adds a line, as it does in the textarea. -->
		<div bind:this={mirror} class="mirror" aria-hidden="true" {@attach (node) => { node.scrollTop = box.scrollTop; }}><mark>{text.slice(0, marked)}</mark>{`${text.slice(marked)} `}</div>
	{/if}
{/snippet}

<div class="composer" class:boxed={actions} class:line class:phone>
	{@render menu?.(text, replace, caret)}
	{#if clips}<ClipMenu bind:this={clipMenu} {text} {caret} {replace} />{/if}
	{#if actions}
		<div class="card" bind:this={card}>
			<div class="field">{@render editor()}</div>
			<div class="actions">{@render actions(text, clear)}</div>
			{#if border}<div class="outline">{@render border(text)}</div>{/if}
		</div>
		{#if footer}<div class="footer">{@render footer()}</div>{/if}
	{:else}
		<div class="field">
			{@render editor()}
			{@render border?.(text)}
		</div>
		<div class="actions">
			{#if text.trim()}
				<Button aria-label="Save as Clip" tip="Save as Clip" onmousedown={(event) => event.preventDefault()} onclick={() => (clipping = true)}><BookmarkSimple /></Button>
			{/if}
			<Button disabled={!text || disabled} onmousedown={(event) => event.preventDefault()} onclick={() => submit(false)}>
				Insert
			</Button>
			<Button
				variant="primary"
				disabled={!text || disabled}
				onmousedown={(event) => event.preventDefault()}
				onclick={() => submit(true)}
			>
				Send
			</Button>
		</div>
	{/if}
</div>
<Dialog bind:open={clipping} full={phone} title="Save as Clip">
	{#if clipping}<ClipEditor draft={text} ondone={() => (clipping = false)} />{/if}
</Dialog>

<style>
	.composer {
		position: relative;
		display: flex;
		flex: none;
		flex-direction: column;
		gap: var(--space-2);
		padding: var(--space-2);
		border-top: var(--border-width) solid var(--border);
		background: var(--surface-1);
	}

	.field {
		position: relative;
		display: grid;
	}

	textarea, .mirror {
		padding: var(--space-2) var(--space-3);
	}

	textarea {
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-md);
		background: var(--color-bg);
		color: var(--color-fg);
		font: inherit;
		resize: none;
	}

	textarea:focus-visible {
		outline: var(--border-width) solid var(--border-strong);
	}

	.mirror {
		position: absolute;
		inset: 0;
		overflow: hidden;
		border: var(--border-width) solid transparent;
		color: transparent;
		white-space: pre-wrap;
		overflow-wrap: break-word;
		pointer-events: none;
	}

	mark {
		margin: 0 calc(-1 * var(--space-1));
		padding: 0 var(--space-1);
		border-radius: var(--radius-sm);
		background: var(--selected-bg);
		color: transparent;
	}

	textarea.code {
		font-family: var(--font-mono);
		font-size: var(--font-size-code);
	}

	.actions {
		display: flex;
		justify-content: flex-end;
		gap: var(--space-2);
	}

	.boxed {
		padding: 0;
		border: none;
		background: none;
	}

	/* Types at the size a sent message shows in its bubble. */
	.boxed textarea:not(.code), .boxed .mirror {
		font-size: var(--font-size-chat);
	}

	.boxed textarea, .boxed .mirror {
		padding: var(--space-3) var(--space-4);
		align-content: safe center;
	}

	.boxed textarea {
		min-height: 2lh;
		max-height: 40vh;
		outline: none;
		field-sizing: content;
	}

	.boxed .actions {
		align-items: center;
		flex-wrap: wrap;
		gap: var(--space-1);
		padding: 0 var(--space-3) var(--space-3) var(--space-2);
		container-type: inline-size;
	}

	.boxed.phone {
		gap: var(--space-2);
	}

	.line .card {
		flex-direction: row;
		align-items: center;
	}

	.line .field {
		flex: 1;
		min-width: 0;
	}

	.boxed.line textarea {
		min-height: 0;
	}

	.line .card textarea, .line .card .mirror {
		border-radius: var(--radius-xl) 0 0 var(--radius-xl);
	}

	.boxed.line .actions {
		padding: 0 var(--space-2) 0 0;
		container-type: normal;
	}

	.card {
		position: relative;
		display: flex;
		flex-direction: column;
		border: var(--border-width) solid var(--border-strong);
		border-radius: var(--radius-xl);
		background: var(--card);
		box-shadow: var(--shadow-card);
	}

	.card:has(> .outline) {
		border-color: transparent;
	}

	.card textarea, .card .mirror {
		border: 0;
		border-radius: var(--radius-xl) var(--radius-xl) 0 0;
		background: none;
	}

	.outline {
		position: absolute;
		inset: calc(-1 * var(--border-width));
		pointer-events: none;
	}

	.footer {
		display: flex;
		align-items: center;
		min-width: 0;
	}

	.boxed.phone .actions {
		justify-content: space-between;
		gap: var(--space-2);
	}

	.boxed.phone textarea, .boxed.phone .mirror {
		font-size: var(--font-size-lg);
	}

	.boxed.phone textarea {
		min-height: 0;
		max-height: 36vh;
	}
</style>
