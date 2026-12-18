<script lang="ts">
	import type { Marks } from '#lib/attention.ts';
	import type { Agent } from '#lib/config.svelte.ts';
	import { hostOf } from '#lib/host.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import { shortenHome } from '#lib/paths.ts';
	import { ownerKey, type Chat, type FoundSession, type Session } from '#lib/device.svelte.ts';
	import type { Git } from '#lib/git.ts';
	import { form } from '#lib/form.ts';
	import { loadToolkit, toolkit, type SetupStep } from '#lib/toolkit.svelte.ts';
	import ChatItem from '#lib/shell/ChatItem.svelte';
	import LaunchpadCards from '#lib/shell/LaunchpadCards.svelte';
	import { loadChatFinder } from '#lib/shell/lazy.ts';
	import type { TabItems } from '#lib/shell/new-tab.ts';
	import type { Searching } from '#lib/shell/session-search.svelte.ts';
	import { untrack } from 'svelte';
	import GitBranch from '~icons/ph/git-branch';

	type Props = {
		projectId: string;
		name: string;
		path: string;
		git?: Git;
		items: TabItems;
		sessions: Session[];
		reading: boolean;
		search: Searching;
		/** Whether the Host has any Session to search, even when this Project has none. */
		searchable: boolean;
		selectable(session: Session): boolean;
		/** Chats in this Project's worktrees that need attention. */
		waiting: Chat[];
		marks: Map<string, Marks>;
		labels: Map<string, string>;
		onread: () => void;
		/** Opens the picker listing every Rig. */
		onrigs: () => void;
		onsession(session: Session | FoundSession, query?: string): void;
		onchat(chat: Chat): void;
		onsetup(agent: Agent, step: SetupStep): void;
	};

	let { projectId, name, path, git, items, sessions, reading, search, searchable, selectable, waiting, marks, labels, onread, onrigs, onsession, onchat, onsetup }: Props = $props();

	const id = $props.id();
	const phone = $derived(form() === 'phone');
	const changes = $derived(git?.isRepo ? git.changes.length : undefined);
	const meta = $derived([git?.branch, changes === undefined ? undefined : changes ? `${changes} changed file${changes === 1 ? '' : 's'}` : 'clean'].filter(Boolean).join(' · '));
	const local = $derived(!hostOf(projectId));
	const agents = $derived(local ? toolkit() : undefined);

	function enter(node: HTMLElement) {
		untrack(onread);
		if (untrack(() => local)) void loadToolkit();
		if (!phone && !document.activeElement?.closest('input, textarea, select, [contenteditable], dialog[open]')) node.querySelector<HTMLElement>('.primary')?.focus();
	}
</script>

<section class="launchpad" class:phone aria-labelledby="{id}-name" {@attach enter}>
	<div class="pad">
		<h2 id="{id}-name">{name}</h2>
		<p class="where" title={path}>{#if phone}<span class="path"><bdi>{shortenHome(path, projectHost(projectId))}</bdi></span>{/if}{#if meta}<span class="meta">{#if git?.branch}<GitBranch aria-hidden="true" />{/if}{meta}</span>{/if}</p>
		<LaunchpadCards {local} {items} shown={phone ? 4 : 6} {agents} {onrigs} {onsetup} />
		{#if waiting.length}
			<section class="recent" aria-labelledby="{id}-waiting">
				<h3 id="{id}-waiting">Waiting</h3>
				<div class="waiting">
					{#each waiting as chat (chat.id)}
						<ChatItem plain {chat} value="chat:{chat.id}" agent={chat.agent} title={chat.title ?? chat.rig} time={chat.created / 1e6} project={labels.get(ownerKey(chat))} status={chat.status} fresh={!chat.title} {...marks.get(chat.id)} size="md" onselect={() => onchat(chat)} />
					{/each}
				</div>
			</section>
		{/if}
		{#if reading || sessions.length || searchable}
			<section class="recent" aria-labelledby="{id}-recent">
				<h3 id="{id}-recent">Recent sessions</h3>
				{#await loadChatFinder() then { default: ChatFinder }}
					<ChatFinder label="Search sessions" {sessions} {reading} {search} {labels} {selectable} {onchat} {onsession} />
				{/await}
			</section>
		{/if}
	</div>
</section>

<style>
	.launchpad {
		display: grid;
		grid-row: 1;
		grid-column: 1 / -1;
		grid-template-columns: minmax(0, 1fr);
		place-items: center;
		padding: var(--space-6);
		overflow-y: auto;
	}

	.launchpad:not(.phone) {
		padding-bottom: calc(var(--space-6) + 16vh);
	}

	.pad {
		width: min(var(--measure-prose), 100%);
	}

	h2 {
		margin: 0;
		font: var(--font-title);
		overflow-wrap: anywhere;
	}

	.where {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		margin: var(--space-2) 0 var(--space-8);
		color: var(--muted-fg);
		white-space: nowrap;
	}

	/* Right-to-left moves the ellipsis to the path's start, keeping its meaningful tail. */
	.path {
		min-width: 0;
		overflow: hidden;
		direction: rtl;
		text-align: left;
		text-overflow: ellipsis;
	}

	.where .meta {
		display: inline-flex;
		flex: none;
		flex-direction: row;
		align-items: center;
		gap: var(--space-1);
	}

	.recent {
		margin-top: var(--space-10);
	}

	.waiting {
		display: flex;
		flex-direction: column;
		margin: 0 calc(-1 * var(--space-3));
	}

	h3 {
		margin: 0 0 var(--space-4);
		font: 500 var(--font-size-lg) var(--font-ui);
	}

	.phone {
		place-items: start stretch;
		padding: var(--space-6);
	}

	.phone h2 {
		font-size: calc(1.65 * var(--font-size-base));
	}

</style>
