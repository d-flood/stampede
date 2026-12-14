<script lang="ts">
	import type { Agent } from '#lib/config.svelte.ts';
	import { logos } from '#lib/chat/sessions.ts';
	import { ready, type SetupStep, type ToolkitAgent } from '#lib/toolkit.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Caret from '#lib/ui/Caret.svelte';
	import Check from '~icons/ph/check-bold';

	/** Without `onsetup`, Install and Sign in are shown but unavailable. */
	let { agents, onsetup }: { agents: ToolkitAgent[]; onsetup?: (agent: Agent, step: SetupStep) => void } = $props();

	const id = $props.id();
	let more = $state(false);
	const featured = $derived(agents.filter((entry) => entry.featured));
	const others = $derived(agents.filter((entry) => !entry.featured));

	function progress(entry: ToolkitAgent) {
		if (!entry.installed) return 'Not installed';
		if (entry.signedIn === false) return 'Not signed in';
		return entry.signedIn ? 'Installed and signed in' : 'Installed';
	}
</script>

{#snippet card(entry: ToolkitAgent, index: number)}
	{@const Logo = logos[entry.agent]}
	<Card element="div" role="group" primary={index === 0 && !ready(entry)} aria-labelledby="{id}-{entry.agent}" aria-describedby="{id}-{entry.agent}-state">
		<span class="agent">
			<span class="logo"><Logo /></span>
			<span class="meta">
				<span class="label" id="{id}-{entry.agent}">{entry.name}</span>
				<span class="state" id="{id}-{entry.agent}-state">{progress(entry)}</span>
			</span>
			{#if !entry.installed}
				<Button disabled={!onsetup} onclick={() => onsetup?.(entry.agent, 'install')}>Install</Button>
			{:else if entry.signedIn !== true}
				<Button variant={entry.signedIn === null ? 'link' : 'default'} disabled={!onsetup} onclick={() => onsetup?.(entry.agent, 'signin')}>Sign in</Button>
			{:else}
				<span class="ready"><Check aria-hidden="true" />Ready</span>
			{/if}
		</span>
	</Card>
{/snippet}

<div class="setup">
	<div class="agents">
		{#each featured as entry, index (entry.agent)}{@render card(entry, index)}{/each}
	</div>
	{#if others.length}
		<Button variant="link" aria-expanded={more} aria-controls="{id}-more" onclick={() => (more = !more)}><Caret />More Agents</Button>
		<div class="agents" id="{id}-more" hidden={!more}>
			{#each others as entry (entry.agent)}{@render card(entry, -1)}{/each}
		</div>
	{/if}
	<p class="note">Stampede runs each Agent's own installer and sign-in. Your sign-in stays with the Agent.</p>
</div>

<style>
	.setup {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: var(--space-2);
	}

	.agents {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 16rem), 1fr));
		gap: var(--space-2);
		align-self: stretch;
	}

	.agents[hidden] {
		display: none;
	}

	.agent {
		display: flex;
		align-items: center;
		gap: var(--space-3);
	}

	.logo {
		display: grid;
		flex: none;
		place-items: center;
		font-size: var(--font-size-lg);
	}

	.meta {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-width: 0;
	}

	.label,
	.state {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.label {
		font-weight: 500;
	}

	.state,
	.note {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.ready {
		display: inline-flex;
		flex: none;
		align-items: center;
		gap: var(--space-1);
		color: var(--status-done);
		font-size: var(--font-size-sm);
		font-weight: 500;
	}

	.note {
		margin: 0;
	}
</style>
