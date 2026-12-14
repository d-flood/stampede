<script lang="ts">
	import { dock } from '#lib/form.ts';
	import {
		addColumn,
		cycleHeading,
		insertLink,
		insertPipe,
		nextCell,
		previousCell,
		toggleBold,
		toggleBullets,
		toggleCode,
		toggleItalic,
		toggleNumbers,
		toggleQuote,
		toggleTasks
	} from '#lib/markdown-editor';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Tooltip from '#lib/ui/Tooltip.svelte';
	import type { Command, EditorView } from '@codemirror/view';
	import { mergeProps } from 'bits-ui';
	import type { Component } from 'svelte';
	import ArrowLineLeft from '~icons/ph/arrow-line-left';
	import ArrowLineRight from '~icons/ph/arrow-line-right';
	import Code from '~icons/ph/code';
	import ColumnsPlusRight from '~icons/ph/columns-plus-right';
	import DotsThree from '~icons/ph/dots-three';
	import Link from '~icons/ph/link';
	import ListBullets from '~icons/ph/list-bullets';
	import ListChecks from '~icons/ph/list-checks';
	import ListNumbers from '~icons/ph/list-numbers';
	import Quotes from '~icons/ph/quotes';
	import SquareSplitHorizontal from '~icons/ph/square-split-horizontal';
	import TextB from '~icons/ph/text-b';
	import TextH from '~icons/ph/text-h';
	import TextItalic from '~icons/ph/text-italic';

	type Tool = { label: string; command: Command; icon: Component };

	let { view, inTable, write, formats, docked = false }: { view: EditorView; inTable: boolean; write: boolean; formats?: Set<Command>; docked?: boolean } = $props();

	const id = $props.id();
	let linking = $state(false);
	let title = $state('');
	let url = $state('');

	const bold = { label: 'Bold', command: toggleBold, icon: TextB };
	const italic = { label: 'Italic', command: toggleItalic, icon: TextItalic };
	const code = { label: 'Code', command: toggleCode, icon: Code };
	const link = { label: 'Link', command: insertLink, icon: Link };
	const writing: Tool[][] = [[
		{ label: 'Heading', command: cycleHeading, icon: TextH },
		bold,
		italic,
		{ label: 'Bulleted list', command: toggleBullets, icon: ListBullets },
		{ label: 'Numbered list', command: toggleNumbers, icon: ListNumbers },
		{ label: 'Task list', command: toggleTasks, icon: ListChecks },
		{ label: 'Quote', command: toggleQuote, icon: Quotes },
		code,
		link,
		{ label: 'Table column divider', command: insertPipe, icon: SquareSplitHorizontal }
	]];
	const table: Tool[][] = [
		[
			{ label: 'Previous cell', command: previousCell, icon: ArrowLineLeft },
			{ label: 'Next cell', command: nextCell, icon: ArrowLineRight },
			{ label: 'Add column', command: addColumn, icon: ColumnsPlusRight }
		],
		[bold, italic, code, link]
	];

	let width = $state(0);
	let slot = $state(0);
	let gap = $state(0);
	const groups = $derived(write ? [writing[0].filter((tool) => tool.command !== insertPipe)] : inTable ? table : writing);
	const tools = $derived(groups.flat());
	const slots = $derived(tools.length + groups.length - 1);
	const shown = $derived(slot ? fitting(Math.floor((width + gap) / (slot + gap))) : tools.length);
	const span = (count: number) => `${count * slot + (count - 1) * gap}px`;
	const overflow = $derived(tools.slice(shown).map(({ label, icon, command }) => ({ label, icon, onselect: () => run(command) })));

	// A divider takes a slot, so the count stops early rather than overlap the More button.
	function fitting(fit: number) {
		if (fit >= slots) return tools.length;
		let used = 1;
		let count = 0;
		for (const [index, group] of groups.entries()) {
			for (const position of group.keys()) {
				used += index && !position ? 2 : 1;
				if (used > fit) return count;
				count++;
			}
		}
		return count;
	}

	function run(command: Command) {
		if (write && command === insertLink) {
			const { from, to } = view.state.selection.main;
			const text = view.state.sliceDoc(from, to);
			url = /^https?:\/\/\S+$/.test(text) ? text : '';
			title = text;
			linking = true;
			return;
		}
		command(view);
		view.focus();
	}

	function addLink(event: SubmitEvent) {
		event.preventDefault();
		const label = title.trim().replace(/[\\\[\]]/g, '\\$&');
		const address = url.trim().replace(/[\s()<>\\]/g, (char) => '%' + char.charCodeAt(0).toString(16));
		if (!address) return;
		view.dispatch(view.state.replaceSelection('[' + (label || address) + '](' + address + ')'), { userEvent: 'input.format', scrollIntoView: true });
		linking = false;
	}

	function measure(row: HTMLElement) {
		const observer = new ResizeObserver(() => {
			width = row.clientWidth;
			gap = parseFloat(getComputedStyle(row).columnGap) || 0;
			slot = row.querySelector('button')?.offsetWidth ?? 0;
		});
		observer.observe(row);
		return () => observer.disconnect();
	}
</script>

{#snippet tool({ label, command, icon: Icon }: Tool)}
	<Tooltip text={label} ignoreNonKeyboardFocus>
		{#snippet children(trigger)}
			<IconButton {...mergeProps(trigger, { onclick: () => run(command) })} {label} pressed={write && [toggleBold, toggleItalic, toggleCode].includes(command) ? !!formats?.has(command) : undefined}><Icon /></IconButton>
		{/snippet}
	</Tooltip>
{/snippet}

<div
	class="formatting"
	class:docked
	role="toolbar"
	aria-label="Formatting"
	tabindex="-1"
	style:flex-basis={docked || !slot ? undefined : span(Math.ceil(slots / 2))}
	style:max-width={docked || !slot ? undefined : span(slots)}
	style:min-width={docked || !slot ? undefined : span(1)}
	onmousedown={(event) => event.preventDefault()}
	{@attach docked ? dock : undefined}
>
	<div class="row" {@attach measure}>
		{#each groups as group, index (index)}
			{#if index && shown > tools.indexOf(group[0])}<span class="divider" aria-hidden="true"></span>{/if}
			{#each group as each (each.label)}
				{#if tools.indexOf(each) < shown}{@render tool(each)}{/if}
			{/each}
		{/each}
		{#if overflow.length}
			<Menu items={overflow} side={docked ? 'top' : 'bottom'} align="end" oncloseautofocus={(event) => (event.preventDefault(), view.focus())}>
				{#snippet trigger(props)}
					<Tooltip text="More formatting" ignoreNonKeyboardFocus>
						{#snippet children(tooltip)}
							<IconButton {...mergeProps(props, tooltip)} label="More formatting"><DotsThree /></IconButton>
						{/snippet}
					</Tooltip>
				{/snippet}
			</Menu>
		{/if}
	</div>
</div>

<Dialog bind:open={linking} title="Insert link" oncloseautofocus={(event) => { event.preventDefault(); view.focus(); }}>
	<form id={id} onsubmit={addLink}>
		<label for="{id}-address">Address</label><TextField id="{id}-address" bind:value={url} required placeholder="https://" spellcheck="false" />
		<label for="{id}-title">Text</label><TextField id="{id}-title" bind:value={title} placeholder={url} />
	</form>
	{#snippet actions()}
		<Button onclick={() => (linking = false)}>Cancel</Button>
		<Button type="submit" form={id} variant="primary" disabled={!url.trim()}>Insert</Button>
	{/snippet}
</Dialog>

<style>
	form {
		display: grid;
		gap: var(--space-3);
	}


	/* Outgrows the path, so buttons leave the More menu before the path widens; wraps only when half can't fit. */
	.formatting {
		flex: 1000 1 auto;
		margin-left: auto;
		outline: none;
	}

	.docked {
		flex: none;
		margin-left: 0;
		padding: var(--space-1);
		border-top: var(--border-width) solid var(--border);
		background: var(--surface-1);
	}

	.row {
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: var(--space-1);
	}

	.docked .row {
		justify-content: center;
	}

	.divider {
		flex: none;
		width: var(--border-width);
		height: calc(var(--target-min) - 2 * var(--space-2));
		margin-inline: var(--space-1);
		background: var(--border);
	}
</style>
