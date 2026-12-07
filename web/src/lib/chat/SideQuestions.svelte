<script lang="ts" module>
	import { SvelteMap } from 'svelte/reactivity';

	/** Where each Chat's card was collapsed, so a new question expands it again. */
	const collapsedAt = new SvelteMap<string, string>();
</script>

<script lang="ts">
	import Text from '#lib/chat/Text.svelte';
	import type { SideProgress, SideQuestion } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Tooltip from '#lib/ui/Tooltip.svelte';
	import { mergeProps } from 'bits-ui';
	import type { Component } from 'svelte';
	import { on } from 'svelte/events';
	import { prefersReducedMotion } from 'svelte/motion';
	import { slide } from 'svelte/transition';
	import ArrowLineDown from '~icons/ph/arrow-line-down';
	import CaretDown from '~icons/ph/caret-down';
	import Check from '~icons/ph/check';
	import Copy from '~icons/ph/copy';
	import GitFork from '~icons/ph/git-fork';
	import X from '~icons/ph/x';

	let { chatId, thread, progress, disabled, forkable, oncancel, ondismiss, onask, oninsert, onfork }: {
		chatId: string;
		thread: SideQuestion[];
		progress?: SideProgress;
		disabled: boolean;
		forkable: boolean;
		oncancel(): void;
		ondismiss(focus: boolean): void;
		onask(question: string): void;
		oninsert(excerpt: string): void;
		onfork(excerpt: string): void;
	} = $props();

	let card = $state<HTMLElement>();
	let copied = $state<number>();
	let timer: ReturnType<typeof setTimeout> | undefined;
	const point = $derived(`${thread.length}\n${thread.at(-1)?.question}`);
	const tail = $derived(`${thread.length}\n${thread.at(-1)?.state}`);
	const collapsed = $derived(collapsedAt.get(chatId) === point);
	const asking = $derived(thread.some(({ state }) => state === 'asking'));
	const thinking = $derived(progress === 'retrying' ? 'Retrying…' : 'Thinking…');

	function collapse(value: boolean) {
		if (value) collapsedAt.set(chatId, point);
		else collapsedAt.delete(chatId);
	}

	function chevron() {
		card?.querySelector<HTMLElement>('[aria-expanded]')?.focus();
	}

	function escape(card: HTMLElement) {
		return on(card, 'keydown', (event) => {
			if (event.key !== 'Escape') return;
			event.stopPropagation();
			event.preventDefault();
			collapse(true);
			chevron();
		});
	}

	function latest(list: HTMLElement) {
		void tail;
		if (list.lastElementChild instanceof HTMLElement) list.scrollTop = list.lastElementChild.offsetTop;
	}

	const quote = (text: string) => text.split('\n').map((line) => (line ? `> ${line}` : '>')).join('\n');
	const excerpt = ({ question, answer }: SideQuestion) => `${quote(`**Side question:** ${question}`)}\n>\n${quote(answer!.trim())}`;

	async function copy(index: number, answer: string) {
		await navigator.clipboard.writeText(answer);
		copied = index;
		clearTimeout(timer);
		timer = setTimeout(() => (copied = undefined), 1500);
	}
</script>

{#snippet action(label: string, Icon: Component, onclick: () => void, off = false, done = false)}
	<Tooltip text={label} delayDuration={0} ignoreNonKeyboardFocus>
		{#snippet children(trigger)}
			<IconButton {...mergeProps(trigger, { onclick })} {label} disabled={off} data-copied={done || undefined}><Icon /></IconButton>
		{/snippet}
	</Tooltip>
{/snippet}

{#if thread.length}
	<section class="card" aria-label="Side question" bind:this={card} {@attach escape}>
		<header>
			<h2>Side question</h2>
			{#if collapsed && asking}<Loading label={thinking} />{/if}
			<IconButton label={collapsed ? 'Expand Side question' : 'Collapse Side question'} aria-expanded={!collapsed} title={collapsed ? 'Expand' : 'Collapse'} onclick={() => collapse(!collapsed)}>
				<span class="chevron" class:collapsed><CaretDown /></span>
			</IconButton>
			<IconButton label="Close Side question" title="Close and discard" {disabled} onclick={(event) => (collapse(false), ondismiss(event.currentTarget.matches(':focus-visible')))}><X /></IconButton>
		</header>
		{#if !collapsed}
			<ol {@attach latest} transition:slide={{ duration: prefersReducedMotion.current ? 0 : 200 }}>
				{#each thread as side, index (index)}
					<li>
						<p class="question">{side.question}</p>
						{#if side.state === 'asking'}
							<div class="row">
								<Loading label={thinking} />
								<Button size="sm" {disabled} onclick={() => (chevron(), oncancel())}>Cancel</Button>
							</div>
						{:else}
							{#if side.answer}<Text item={{ kind: 'text', text: side.answer, streaming: false, phase: 'final' }} />{/if}
							{#if side.notice}<p class="note">{side.notice}</p>{/if}
							{#if side.copy && side.state === 'answered'}<p class="note">From a copy of the conversation</p>{/if}
							{#if side.state === 'answered' && side.answer}
								{@const answer = side.answer}
								<div class="actions">
									{@render action(copied === index ? 'Copied' : 'Copy answer', copied === index ? Check : Copy, () => copy(index, answer), false, copied === index)}
									{@render action('Insert in Composer', ArrowLineDown, () => oninsert(excerpt(side)))}
									{@render action('Fork with this answer', GitFork, () => onfork(excerpt(side)), disabled || !forkable)}
								</div>
							{/if}
							{#if side.state === 'failed'}
								<div class="row">
									<p class="error">{side.error}</p>
									{#if !asking}<Button size="sm" {disabled} onclick={() => (chevron(), onask(side.question))}>Ask again</Button>{/if}
								</div>
							{:else if side.error}
								<p class="error">{side.error}</p>
							{/if}
							{#if side.state === 'cancelled'}<p class="note">Cancelled</p>{/if}
						{/if}
					</li>
				{/each}
			</ol>
		{/if}
	</section>
{/if}

<style>
	.card {
		display: flex;
		flex-direction: column;
		min-width: 0;
		min-height: 0;
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
		background: var(--card);
		box-shadow: var(--shadow-card);
	}

	header {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		padding: var(--space-1) var(--space-1) var(--space-1) var(--space-4);
	}

	h2 {
		flex: 1;
		min-width: 0;
		margin: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-weight: 600;
	}

	.chevron {
		display: inline-grid;
		transition: rotate var(--dur-med) var(--ease-out);
	}

	.chevron.collapsed {
		rotate: 180deg;
	}

	ol {
		position: relative;
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		max-height: 35dvh;
		margin: 0;
		padding: 0 var(--space-4) var(--space-3);
		overflow-y: auto;
		overscroll-behavior: contain;
		list-style: none;
	}

	li {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
	}

	li + li {
		padding-top: var(--space-3);
		border-top: var(--border-width) solid var(--border);
	}

	p {
		margin: 0;
		overflow-wrap: anywhere;
	}

	.question {
		font-family: var(--font-chat);
		font-size: var(--font-size-chat);
		font-weight: 600;
		white-space: pre-wrap;
	}

	.note {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.error {
		min-width: 0;
		color: var(--ansi-1);
		font-size: var(--font-size-sm);
	}

	.row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
	}

	.actions {
		display: flex;
		margin-left: calc(-1 * var(--space-2));
	}

	.actions :global(button[data-copied]) {
		color: var(--status-done);
	}
</style>
