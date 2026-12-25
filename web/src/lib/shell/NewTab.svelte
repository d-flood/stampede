<script lang="ts">
	import type { TabItem, TabItems } from '#lib/shell/new-tab.ts';
	import Dialog from '#lib/ui/Dialog.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import NavList from '#lib/ui/NavList.svelte';

	type Props = { open: boolean; items: TabItems };

	let { open = $bindable(), items }: Props = $props();
	const id = $props.id();
	let started = false;

	function start(item: TabItem) {
		started = true;
		open = false;
		item.onselect();
	}
</script>

{#snippet item(entry: TabItem, index: string, detail?: string)}
	{@const Icon = entry.icon}
	<li>
		<ListItem element="button" size="md" aria-labelledby="{id}-{index}" aria-describedby={detail && `${id}-${index}-detail`} onclick={() => start(entry)}>
			<span class="icon">{#if Icon}<Icon />{/if}</span>
			<span class="label" id="{id}-{index}">{entry.label}</span>
			{#if detail}<span class="detail" id="{id}-{index}-detail">{detail}</span>{/if}
		</ListItem>
	</li>
{/snippet}

<Dialog bind:open sheet title="New Tab" oncloseautofocus={(event) => started && (event.preventDefault(), (started = false))}>
	<section class="list" aria-labelledby="{id}-rigs">
		<ListLabel element="h3" id="{id}-rigs">Rigs</ListLabel>
		<NavList element="ul">
			{#each items.rigs as rig, index (rig.label)}
				{@render item(rig, `rig-${index}`, rig.model)}
			{/each}
		</NavList>
	</section>
	<section class="list" aria-labelledby="{id}-tools">
		<ListLabel element="h3" id="{id}-tools">Open</ListLabel>
		<NavList element="ul">
			{#each items.tools as tool, index (tool.label)}
				{@render item(tool, `tool-${index}`)}
			{/each}
			{@render item(items.history, 'history')}
		</NavList>
	</section>
	{#if items.advanced.length}
		<section class="list" aria-labelledby="{id}-advanced">
			<ListLabel element="h3" id="{id}-advanced">Advanced</ListLabel>
			<NavList element="ul">
				{#each items.advanced as tool, index (tool.label)}
					{@render item(tool, `advanced-${index}`)}
				{/each}
			</NavList>
		</section>
	{/if}
</Dialog>

<style>
	.list + .list {
		margin-top: var(--space-4);
	}

	.icon {
		display: inline-grid;
		flex: none;
		place-items: center;
		width: 1.25em;
		color: var(--muted-fg);
	}

	.label {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.detail {
		flex: none;
		max-width: 40%;
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
