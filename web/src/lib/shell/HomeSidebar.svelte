<script lang="ts">
	import { currentThread, type Assistant } from '#lib/assistants.svelte.ts';
	import { form } from '#lib/form.ts';
	import { openAutomations } from '#lib/automations.svelte.ts';
	import { openIntegrations } from '#lib/integrations.svelte.ts';
	import { openMemory } from '#lib/memory.svelte.ts';
	import type Home from '#lib/shell/Home.svelte';
	import Badge from '#lib/ui/Badge.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import Alarm from '~icons/ph/alarm';
	import Brain from '~icons/ph/brain';
	import Eye from '~icons/ph/eye';
	import Power from '~icons/ph/power';
	import PuzzlePiece from '~icons/ph/puzzle-piece';
	import Trash from '~icons/ph/trash';
	import SlidersHorizontal from '~icons/ph/sliders-horizontal';

	let { assistant, view }: { assistant: Assistant; view: Home } = $props();
	const thread = $derived(currentThread(assistant));
	const knowledge = $derived((assistant.identityProposals ?? 0) + (assistant.suggestions ?? 0));
</script>

<div class="actions">
	<ListItem element="button" size="md" aria-haspopup="dialog" onclick={() => view.chooseDefault()}>
		<SlidersHorizontal />Default Rig <span class="rig" title={assistant.defaultRig}>{assistant.defaultRig}</span>
	</ListItem>
	<ListItem element="button" size="md" aria-haspopup="dialog" onclick={() => openMemory()}>
		<Brain />What Home knows {#if knowledge}<Badge tone="waiting" small title="{knowledge} to review">{knowledge}</Badge>{/if}
	</ListItem>
	<ListItem element="button" size="md" aria-haspopup="dialog" onclick={() => openIntegrations()}>
		<PuzzlePiece />Integrations {#if assistant.proposals}<Badge tone="waiting" small title="{assistant.proposals} to review">{assistant.proposals}</Badge>{/if}
	</ListItem>
	<ListItem element="button" size="md" aria-haspopup="dialog" onclick={() => openAutomations()}><Alarm />Automations</ListItem>
	<ListItem element="button" size="md" aria-haspopup="dialog" onclick={() => view.chooseProjects()}><Eye />What Home can read</ListItem>
	{#if form() === 'phone' && thread && !thread.default}
		{@const held = thread}
		<ListItem element="button" size="md" aria-haspopup="dialog" onclick={() => view.remove(held)}><Trash />Remove Thread…</ListItem>
	{/if}
	<ListItem element="button" size="md" aria-haspopup="dialog" onclick={() => view.turnOff()}><Power />Turn Home off…</ListItem>
</div>

<style>
	.actions {
		flex: 1;
		padding-inline: var(--space-2);
		overflow-y: auto;
	}

	.rig {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		color: var(--muted-fg);
		text-align: end;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
