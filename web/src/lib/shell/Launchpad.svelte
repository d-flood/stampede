<script lang="ts">
	import type { Agent } from '#lib/config.svelte.ts';
	import { hostOf } from '#lib/host.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import { shortenHome } from '#lib/paths.ts';
	import { ownerKey, type Chat, type FoundSession, type Session } from '#lib/device.svelte.ts';
	import type { Git } from '#lib/git.ts';
	import { form } from '#lib/form.ts';
	import { loadToolkit, ready, toolkit, type SetupStep } from '#lib/toolkit.svelte.ts';
	import AgentSetup from '#lib/shell/AgentSetup.svelte';
	import ChatFinder from '#lib/shell/ChatFinder.svelte';
	import ChatItem from '#lib/shell/ChatItem.svelte';
	import { openSettings } from '#lib/shell/Settings.svelte';
	import type { TabItems } from '#lib/shell/new-tab.ts';
	import type { Searching } from '#lib/shell/session-search.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Shortcut from '#lib/ui/Shortcut.svelte';
	import { untrack } from 'svelte';
	import GitBranch from '~icons/ph/git-branch';
	import Plus from '~icons/ph/plus';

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
		labels: Map<string, string>;
		onread: () => void;
		/** Opens the picker listing every Rig. */
		onrigs: () => void;
		onsession(session: Session | FoundSession, query?: string): void;
		onchat(chat: Chat): void;
		onsetup(agent: Agent, step: SetupStep): void;
	};

	let { projectId, name, path, git, items, sessions, reading, search, searchable, selectable, waiting, labels, onread, onrigs, onsession, onchat, onsetup }: Props = $props();

	const id = $props.id();
	const phone = $derived(form() === 'phone');
	const changes = $derived(git?.isRepo ? git.changes.length : undefined);
	const meta = $derived([git?.branch, changes === undefined ? undefined : changes ? `${changes} changed file${changes === 1 ? '' : 's'}` : 'clean'].filter(Boolean).join(' · '));
	const rigs = $derived(items.rigs.slice(0, phone ? 4 : 6));
	const local = $derived(!hostOf(projectId));
	const agents = $derived(local ? toolkit() : undefined);
	const unready = $derived(agents && !agents.some(ready));
	const adding = $derived(agents?.some((entry) => !ready(entry)) && !unready);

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
		{#if unready && agents}
			<section aria-labelledby="{id}-setup">
				<h3 id="{id}-setup">Set up an Agent to start a Chat</h3>
				<AgentSetup {agents} {onsetup} />
			</section>
		{:else}
			<div class="rigs">
				{#each rigs as { label, icon: Icon, model, shortcut, onselect }, index (label)}
					<Card primary={index === 0} aria-labelledby="{id}-rig-{index}" aria-describedby="{id}-model-{index}" onclick={onselect}>
						<span class="rig">
							{#if Icon}<span class="logo"><Icon /></span>{/if}
							<span class="meta">
								<span class="label" id="{id}-rig-{index}">{label}</span>
								<span class="model" id="{id}-model-{index}">{model || 'Default model'}</span>
							</span>
							{#if shortcut && !phone}<span class="hint" aria-hidden="true"><Shortcut keys={shortcut} /></span>{/if}
						</span>
					</Card>
				{:else}
					<Card primary aria-labelledby="{id}-create" aria-describedby="{id}-create-help" onclick={() => openSettings('rigs')}>
						<span class="rig">
							<span class="logo"><Plus /></span>
							<span class="meta">
								<span class="label" id="{id}-create">Create a Rig</span>
								<span class="model" id="{id}-create-help">Pick an Agent, model and mode</span>
							</span>
						</span>
					</Card>
				{/each}
			</div>
			{#if items.rigs.length > rigs.length || adding}
				<div class="all" class:adding>
					{#if adding}<Button variant="link" onclick={() => openSettings('agents')}>Add another Agent</Button>{/if}
					{#if items.rigs.length > rigs.length}<Button variant="link" onclick={onrigs}>All {items.rigs.length} Rigs…</Button>{/if}
				</div>
			{/if}
		{/if}
		<div class="tools" class:single={items.tools.length === 1}>
			{#each items.tools as { label, icon: Icon, shortcut, onselect } (label)}
				<Card onclick={onselect}>
					<span class="tool">
						{#if Icon}<Icon />{/if}
						<span class="label">{label}</span>
						{#if shortcut && !phone}<span class="hint" aria-hidden="true"><Shortcut keys={shortcut} /></span>{/if}
					</span>
				</Card>
			{/each}
		</div>
		{#if waiting.length}
			<section class="recent" aria-labelledby="{id}-waiting">
				<h3 id="{id}-waiting">Waiting</h3>
				<div class="waiting">
					{#each waiting as chat (chat.id)}
						<ChatItem plain value="chat:{chat.id}" agent={chat.agent} title={chat.title ?? chat.rig} time={chat.created / 1e6} project={labels.get(ownerKey(chat))} status={chat.status} fresh={!chat.title} size="md" onselect={() => onchat(chat)} />
					{/each}
				</div>
			</section>
		{/if}
		{#if reading || sessions.length || searchable}
			<section class="recent" aria-labelledby="{id}-recent">
				<h3 id="{id}-recent">Recent sessions</h3>
				<ChatFinder label="Search sessions" {sessions} {reading} {search} {labels} {selectable} steady {onsession} />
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

	.launchpad:not(.phone) h2 {
		text-align: center;
	}

	.launchpad:not(.phone) .where {
		align-items: center;
		justify-content: center;
	}

	.launchpad:not(.phone) .path {
		max-width: 100%;
		text-align: center;
	}

	.pad {
		width: min(var(--measure), 100%);
	}

	h2 {
		margin: 0;
		font: 600 calc(2 * var(--font-size-base))/1.2 var(--font-ui);
		overflow-wrap: anywhere;
	}

	.where {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		margin: var(--space-1) 0 var(--space-6);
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

	.rigs {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: var(--space-2);
	}

	.rigs > :global(:only-child) {
		grid-column: 1 / -1;
	}

	.all {
		display: flex;
		justify-content: flex-end;
		margin-top: var(--space-1);
	}

	.all.adding {
		justify-content: space-between;
	}

	.rig {
		display: flex;
		align-items: center;
		gap: var(--space-3);
		height: 100%;
	}

	.logo {
		display: grid;
		place-items: center;
		font-size: var(--font-size-lg);
	}

	.meta {
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.label,
	.model {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.rig .label {
		font-weight: 500;
	}

	.model {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.hint {
		margin-left: auto;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		white-space: nowrap;
	}

	.tools {
		display: grid;
		grid-auto-flow: column;
		grid-auto-columns: minmax(0, 1fr);
		gap: var(--space-2);
		margin-top: var(--space-3);
	}

	.tool {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		min-width: 0;
	}

	.tool :global(svg) {
		flex: none;
		color: var(--muted-fg);
	}

	.recent {
		margin-top: 1.75rem;
	}

	.waiting {
		display: flex;
		flex-direction: column;
		margin: 0 calc(-1 * var(--space-3));
	}

	h3 {
		margin: 0 0 var(--space-4);
		color: var(--muted-fg);
		font: 500 var(--font-size-sm) var(--font-ui);
	}

	.phone {
		place-items: start stretch;
		padding: var(--space-6) 1rem;
	}

	.phone h2 {
		font-size: 1.625rem;
	}

	.phone .rigs {
		grid-template-columns: minmax(0, 1fr);
	}

	.phone .tool {
		flex-direction: column;
		gap: var(--space-1);
		font-size: var(--font-size-sm);
	}

	.phone .tools.single .tool {
		flex-direction: row;
		gap: var(--space-2);
		font-size: var(--font-size-base);
	}

</style>
