<script lang="ts">
	import type { Agent } from '#lib/config.svelte.ts';
	import { form } from '#lib/form.ts';
	import { ready, settingUp, type SetupStep, type ToolkitAgent } from '#lib/toolkit.svelte.ts';
	import WorkAgents from '#lib/shell/WorkAgents.svelte';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import AgentSetup from '#lib/shell/AgentSetup.svelte';
	import { openSettings } from '#lib/shell/Settings.svelte';
	import type { DrawerItems } from '#lib/shell/new-tab.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Shortcut from '#lib/ui/Shortcut.svelte';
	import CaretDown from '~icons/ph/caret-down';
	import ChatCircle from '~icons/ph/chat-circle';
	import Plus from '~icons/ph/plus';

	type Props = {
		items: DrawerItems;
		shown: number;
		/** The Host's Agents; without them, Agent setup stays hidden. */
		agents?: ToolkitAgent[];
		onrigs(): void;
		onsetup?(agent: Agent, step: SetupStep): void;
	};

	let { items, shown, agents, onrigs, onsetup }: Props = $props();

	const id = $props.id();
	const phone = $derived(form() === 'phone');
	const rigs = $derived(items.rigs.slice(0, shown));
	const work = $derived(hostInfo().edition === 'work');
	let selected = $state<string>();
	const current = $derived(items.rigs.find((item) => item.label === selected) ?? rigs[0]);
	const unready = $derived(agents && !agents.some(ready) && (!work || !rigs.length));
	const quickStart = $derived(work && items.tools.length > 0 && agents && !unready && current);
	const finishing = $derived(work && !unready && settingUp());
	const adding = $derived(agents?.some((entry) => !ready(entry)) && !unready && !finishing);
</script>

{#if work && !agents}
	<WorkAgents />
{:else if unready && agents}
	<section aria-labelledby="{id}-setup">
		<h3 id="{id}-setup">Set up an Agent to start a Chat</h3>
		{#if work}<WorkAgents />{:else}<AgentSetup {agents} {onsetup} />{/if}
	</section>
{:else if quickStart}
	<div class="actions" class:phone>
		<div class="start">
			<Button size="lg" variant="primary" onclick={current.onselect} tip={current.shortcut}><ChatCircle />New Chat</Button>
			<Menu items={items.rigs.map(({ icon, label, model }) => ({ icon, label, hint: model, checked: label === current.label, onselect: () => (selected = label) }))}>
				{#snippet trigger(props)}
					<Button {...props} size="lg" variant="ghost" aria-label="Rig: {current.label}">
						{#if current.icon}<current.icon />{/if}
						<span class="label">{current.label}</span><CaretDown />
					</Button>
				{/snippet}
			</Menu>
		</div>
		<div class="others">
			{#each items.tools as { label, icon: Icon, shortcut, onselect } (label)}
				<Button size="lg" variant="outline" onclick={onselect} tip={shortcut}>{#if Icon}<Icon />{/if}{label}</Button>
			{/each}
		</div>
	</div>
	{#if adding}
		<div class="add"><Button variant="link" onclick={() => openSettings('agents')}><Plus />Add another Agent</Button></div>
	{/if}
{:else}
	<div class="rigs" class:phone>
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
{#if finishing}
	<section class="finishing" aria-labelledby="{id}-finishing">
		<h3 id="{id}-finishing">Finish setting up your Agents</h3>
		<WorkAgents />
	</section>
{/if}
{#if items.tools.length && !quickStart}
	<div class="tools" class:phone class:single={items.tools.length === 1}>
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
{/if}

<style>
	h3 {
		margin: 0 0 var(--space-4);
		color: var(--muted-fg);
		font: 500 var(--font-size-sm) var(--font-ui);
	}

	.finishing {
		margin-top: var(--space-6);
	}

	.actions:not(.phone) {
		--target-min: calc(var(--space-6) * 2);
	}

	.actions,
	.others,
	.start {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		min-width: 0;
	}

	.actions,
	.others {
		flex-wrap: wrap;
		gap: var(--space-3);
	}

	.actions.phone > div {
		flex-basis: 100%;
	}

	.phone .others > :global(button) {
		flex: auto;
	}

	.add {
		margin-top: var(--space-3);
		font-size: var(--font-size-sm);
	}

	.start {
		margin-right: auto;
	}

	.start :global(button) {
		min-width: 0;
	}

	.start :global(svg) {
		flex: none;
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
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 9rem), 1fr));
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

	.rigs.phone {
		grid-template-columns: minmax(0, 1fr);
	}

	.tools.phone:not(.single) {
		grid-template-columns: repeat(2, minmax(0, 1fr));
	}

	.tools.phone .tool {
		flex-direction: column;
		gap: var(--space-1);
		font-size: var(--font-size-sm);
	}

	.tools.phone.single .tool {
		flex-direction: row;
		gap: var(--space-2);
		font-size: var(--font-size-base);
	}
</style>
