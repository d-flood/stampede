<script lang="ts">
	import { agentNames, ago, logos } from '#lib/chat/sessions.ts';
	import type { Agent } from '#lib/config.svelte.ts';
	import type { FoundSession } from '#lib/device.svelte.ts';
	import { ownerKey, type Owner } from '#lib/owner.ts';
	import { tabKey } from '#lib/tabs.ts';
	import { linkTab } from '#lib/ui/link-tab.svelte.ts';
	import Highlight from '#lib/ui/Highlight.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import TabMarks, { type Status } from '#lib/ui/TabMarks.svelte';
	import { Command, mergeProps } from 'bits-ui';
	import type { Snippet } from 'svelte';
	import Eye from '~icons/ph/eye';

	type Props = {
		value: string;
		chat?: { id: string; owner: Owner };
		highlighted?: boolean;
		agent?: Agent;
		/** Replaces the Agent's logo in the leading slot. */
		lead?: Snippet;
		title: string;
		/** A second line under the title. */
		detail?: string | null;
		code?: string;
		age?: string;
		failed?: boolean;
		/** Milliseconds since the epoch. */
		time?: number;
		/** Names the Chat's Project in lists that span Projects: beside `time`, else on the second line. */
		project?: string;
		status?: Status;
		fresh?: boolean;
		/** Marks a finished Chat that needs attention until viewed. */
		unseen?: boolean;
		current?: boolean;
		/** The accessible name, for a row whose title alone is ambiguous. */
		label?: string;
		size?: 'md';
		/** The matching message that found this Session, and how many of its messages matched. */
		excerpt?: NonNullable<FoundSession['excerpt']> & { matches: number };
		open?: boolean;
		ended?: boolean;
		disabled?: boolean;
		/** Renders a button for lists outside a Command menu. */
		plain?: boolean;
		trigger?: Record<string, unknown>;
		onselect?(): void;
		/** Reveals a Peek control on hover and focus, for plain rows. */
		onpeek?(): void;
		/** Offers Dismiss in an Ended row's context menu. */
		ondismiss?(): void;
	};

	let { value, chat, highlighted, agent, lead, title, detail, code, age, failed = false, time, project, status, fresh = false, unseen = false, current = false, label, size, excerpt, open = false, ended = false, disabled = false, plain = false, trigger = {}, onselect, onpeek, ondismiss }: Props = $props();

	const identity = $derived(chat && tabKey(ownerKey(chat), chat.id));
	const Icon = $derived(agent && logos[agent]);
	const id = $props.id();
	const placed = $derived(!!project && time === undefined);
	const description = $derived([(detail || code) && `${id}-why`, age !== undefined && `${id}-age`].filter(Boolean).join(' ') || undefined);
</script>

{#snippet line()}
	<span class="title" {title}>{title}</span>
	{#if status || unseen || failed}<span class="status"><TabMarks {status} {fresh} {unseen} {failed} /></span>{/if}
	{#if age !== undefined}<span class="age" id="{id}-age">{age}</span>{/if}
	{#if time !== undefined}
		<span class="meta" class:aligned={!!status && !open} class:open class:scoped={!!project}>
			{#if project}<span class="project">{project}</span><span aria-hidden="true">·</span>{/if}
			<span aria-hidden="true">{ago(time)}</span>
			{#if open}<span aria-hidden="true">·</span><span>Open</span>{:else if ended}<span aria-hidden="true">·</span><span>Ended</span>{/if}
		</span>
	{/if}
{/snippet}

{#snippet leading()}
	<span class="icon">{#if lead}{@render lead()}{:else if Icon}<Icon />{/if}</span>
{/snippet}

{#snippet row(props: Record<string, unknown>)}
	<ListItem {...props} {size} {@attach !!identity && linkTab(identity, () => !!highlighted)}>
		{#if excerpt}
			<span class="found">
				{@render leading()}
				<span class="line">{@render line()}</span>
				<span class="excerpt">
					<span class="quote"><span class="who">{excerpt.who === 'user' ? 'You' : agentNames[agent!]}</span> <Highlight text={excerpt.text} ranges={excerpt.ranges} /></span>
					{#if excerpt.matches > 1}<span class="more" title="{excerpt.matches - 1} more matching messages">+{excerpt.matches - 1}</span>{/if}
				</span>
			</span>
		{:else if detail || code || placed}
			{@render leading()}
			<span class="lines">
				<span class="line">{@render line()}</span>
				<span class="detail" title={[detail, code].filter(Boolean).join(' ') || undefined}>{#if placed}{project}{#if detail || code}<span aria-hidden="true">{' · '}</span>{/if}{/if}{#if detail || code}<span class="why" class:failed id="{id}-why">{detail}{#if code}{' '}<code>{code}</code>{/if}</span>{/if}</span>
			</span>
		{:else}
			{@render leading()}
			{@render line()}
		{/if}
	</ListItem>
{/snippet}

{#snippet item(context: Record<string, unknown>)}
	{#if plain}
		{@render row(mergeProps(context, { element: 'button', tabindex: 0, onclick: onselect, disabled, 'aria-current': current || undefined, 'aria-label': label, 'aria-describedby': label ? description : undefined }))}
	{:else}
		<Command.Item {value} {disabled} onSelect={onselect}>
			{#snippet child({ props })}
				{@render row(mergeProps(context, props))}
			{/snippet}
		</Command.Item>
	{/if}
{/snippet}

{#if ended && ondismiss}
	<Menu context items={[{ label: 'Dismiss', onselect: ondismiss }]}>
		{#snippet trigger(props)}
			{@render item(props)}
		{/snippet}
	</Menu>
{:else if onpeek}
	<span class="peekable">
		{@render item(trigger)}
		<span class="peek"><IconButton label="Peek" title="Peek · Space" tabindex={-1} onclick={onpeek}><Eye /></IconButton></span>
	</span>
{:else}
	{@render item(trigger)}
{/if}

<style>
	.icon {
		display: inline-grid;
		flex: none;
		place-items: center;
		width: 1.25em;
		height: 1.25em;
	}

	/* Indents the excerpt under the title by the row's own icon gap. */
	.found {
		display: grid;
		flex: 1;
		grid-template-columns: auto minmax(0, 1fr);
		align-items: center;
		column-gap: inherit;
		row-gap: var(--space-1);
		min-width: 0;
		padding-block: var(--space-1);
	}

	.line {
		display: flex;
		align-items: center;
		min-width: 0;
	}

	.lines {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-width: 0;
		padding-block: var(--space-1);
	}

	/* Holds one line whatever the text, so a working Chat's changing activity never resizes the row. */
	.detail {
		height: 1lh;
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-weight: normal;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.why.failed {
		color: var(--ansi-1);
	}

	.detail code {
		font-family: var(--font-mono);
	}

	.age {
		flex: none;
		margin-inline-start: var(--space-1);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
	}

	.excerpt {
		display: flex;
		grid-column: 2;
		align-items: flex-end;
		gap: var(--space-2);
		min-width: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.quote {
		display: -webkit-box;
		flex: 1;
		min-width: 0;
		overflow: hidden;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		overflow-wrap: anywhere;
	}

	.who {
		color: var(--color-fg);
		font-weight: 500;
	}

	.more {
		flex: none;
		font-variant-numeric: tabular-nums;
	}

	.title {
		flex: 1;
		min-width: 0;
		margin-inline-end: var(--space-3);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.status {
		display: inline-grid;
		flex: none;
		place-items: center;
		width: 1.25em;
		height: 1.25em;
	}

	/* Caps a long Project label so the title keeps most of the row. */
	.meta {
		display: flex;
		flex: none;
		justify-content: flex-end;
		gap: var(--space-1);
		max-width: 40%;
		color: var(--muted-fg);
		font-size: calc(var(--font-size-sm) - 1px);
		white-space: nowrap;
	}

	/* Gives a found row's meta more room, since its excerpt already says why it matched. */
	.found .meta,
	.meta.open {
		max-width: 60%;
	}

	.peekable {
		position: relative;
		display: flex;
		contain: layout style;
	}

	/* Covers the age, or the mark when there is none, so the row keeps its layout. */
	.peek {
		position: absolute;
		top: 0;
		right: var(--space-1);
		bottom: 0;
		display: flex;
		align-items: center;
		visibility: hidden;
	}

	.peekable:has(:focus-visible) .peek {
		visibility: visible;
	}

	.peekable:has(:focus-visible) :is(.age, .status:last-child) {
		visibility: hidden;
	}

	@media (hover: hover) {
		.peekable:hover .peek {
			visibility: visible;
		}

		.peekable:hover :is(.age, .status:last-child) {
			visibility: hidden;
		}
	}

	@container rail-tab (width < 10em) {
		.age {
			display: none;
		}

		.peekable:has(:focus-visible) .status {
			visibility: hidden;
		}

		@media (hover: hover) {
			.peekable:hover .status {
				visibility: hidden;
			}
		}
	}

	.meta.aligned {
		width: 4.75rem;
	}

	.meta.aligned.scoped {
		width: min(8.75rem, 32%);
	}

	.meta > * {
		flex: none;
	}

	.meta > .project {
		flex: 0 1 auto;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
	}
</style>
