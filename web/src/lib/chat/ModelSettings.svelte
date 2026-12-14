<script lang="ts">
	import { agentNames, logos } from '#lib/chat/sessions.ts';
	import type { Agent } from '#lib/config.svelte.ts';
	import { chosen, type Choice, type Setting, type Settings } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import CaretDown from '~icons/ph/caret-down';
	import CaretUp from '~icons/ph/caret-up';
	import Check from '~icons/ph/check-bold';
	import X from '~icons/ph/x';

	let { agent, settings, ready, choices, onrun, onclose }: {
		agent: Agent;
		settings: Settings;
		ready: boolean;
		choices: Record<Setting, Choice[]>;
		onrun(setting: Setting, value: string): void;
		onclose(): void;
	} = $props();

	let expanded = $state(false);
	const Logo = $derived(logos[agent]);
	const models = $derived(choices.model);
	const short = $derived(models.length <= 3 ? models : models
		.filter((choice) => choice.value !== 'default' || settings.model === 'default')
		.filter((choice, i) => i < 3 || choice.value === settings.model));
	const pending = (setting: Setting) => settings.pending?.includes(setting) ? ' · next turn' : '';
	const options = (setting: 'effort' | 'speed') => choices[setting].map(({ value, label, detail }) => ({
		value,
		label: label === 'xhigh' ? 'Extra high' : label.replace(/^./, (first) => first.toUpperCase()),
		tip: setting === 'effort' ? detail : undefined
	}));
	const efforts = $derived(options('effort'));
	const speeds = $derived(options('speed'));
	const speed = $derived(chosen('speed', settings, choices));
	const levels = $derived(efforts.filter((option) => option.value !== 'persistent').map((option) => option.value));

	function move(event: KeyboardEvent) {
		const { key, target } = event;
		if (!(target instanceof HTMLButtonElement)) return;
		const group = target.closest('[role="radiogroup"], [role="group"]');
		if (!group || !['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight'].includes(key)) return;
		event.preventDefault();
		const buttons = [...group.querySelectorAll('button')];
		const delta = key === 'ArrowDown' || key === 'ArrowRight' ? 1 : -1;
		const next = buttons[(buttons.indexOf(target) + delta + buttons.length) % buttons.length];
		next.focus();
		if (next.role === 'radio') next.click();
	}
</script>

{#snippet fold(value: string)}
	{#if value === 'persistent'}
		<span class="infinity" aria-hidden="true">∞</span>
	{:else}
		{@const height = 7 + 11 * levels.indexOf(value) / Math.max(1, levels.length - 1)}
		<svg class="fold" aria-hidden="true" viewBox="0 0 32 20" fill="currentColor">
			<path d="M1 18 L19 {18 - height} L13 18Z" />
			<path d="M19 {18 - height} L28 18 H13Z" opacity=".52" />
			<path d="M19 {18 - height} L31 {18 - height * .54} L25 {18 - height * .23}Z" opacity=".85" />
		</svg>
	{/if}
{/snippet}

<div class="settings">
	<header>
		<span class="logo" aria-hidden="true"><Logo /></span>
		<strong>{agent === 'claude-code' ? 'Claude' : agentNames[agent]}{pending('model')}</strong>
		{#if short.length < models.length}
			<Button variant="ghost" size="sm" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>
				{expanded ? 'Show fewer' : 'All models'}
				{#if expanded}<CaretUp aria-hidden="true" />{:else}<CaretDown aria-hidden="true" />{/if}
			</Button>
		{/if}
		<IconButton label="Close model settings" onclick={onclose}><X /></IconButton>
	</header>
	<div class="models" role="group" aria-label="Model">
		{#each expanded ? models : short as choice (choice.value)}
			{@const selected = choice.value === settings.model}
			<ListItem onkeydown={move} element="button" size="md" aria-pressed={selected} data-selected={selected || undefined} onclick={() => onrun('model', choice.value)}>
				<span class="name" class:selected>{choice.label}</span>
				{#if choice.detail}<span class="hint">{choice.detail}</span>{/if}
				<span class="check" aria-hidden="true">{#if selected}<Check />{/if}</span>
			</ListItem>
		{:else}
			{#if ready}<span class="hint">No models available</span>{:else}<Loading label="Loading models…" />{/if}
		{/each}
	</div>
	{#if efforts.length}
		<section>
			<strong>Effort{pending('effort')}</strong>
			<Segmented onkeydown={move} aria-label="Effort" options={efforts} illustration={fold} bind:value={() => settings.effort ?? '', (value) => onrun('effort', value)} />
		</section>
	{/if}
	{#if speeds.length}
		<section>
			<div class="row">
				<strong>Speed{pending('speed')}</strong>
				<Segmented onkeydown={move} aria-label="Speed" options={speeds} bind:value={() => speed ?? '', (value) => onrun('speed', value)} />
			</div>
			{#each choices.speed as item}
				{#if item.detail}<span class="hint">{item.label.replace(/^./, (first) => first.toUpperCase())} · {item.detail}</span>{/if}
			{/each}
		</section>
	{/if}
	{#if choices.ultracode.length}
		<section>
			<div class="row">
				<strong>Ultracode{pending('ultracode')}</strong>
				<Toggle aria-label="Ultracode" bind:checked={() => settings.ultracode === 'on', (checked) => onrun('ultracode', checked ? 'on' : 'off')} />
			</div>
		</section>
	{/if}
</div>

<style>
	.settings {
		min-height: 0;
		overflow-y: auto;
		overscroll-behavior: contain;
		padding: var(--space-2);
		color: var(--color-fg);
		overflow-wrap: anywhere;
		--target-min: max(var(--space-10), var(--tree-row));
	}

	header, .row {
		display: flex;
		align-items: center;
		gap: var(--space-2);
	}

	header {
		padding: 0 var(--space-1) var(--space-2) var(--space-3);
	}

	strong {
		font-weight: 500;
		flex: 1;
	}

	.logo, .check {
		display: inline-flex;
		flex: none;
		font-size: var(--font-size-lg);
	}

	.check {
		width: 1em;
		color: var(--accent);
		font-size: var(--font-size-sm);
	}

	.models {
		max-height: calc(5 * (var(--target-min) + var(--space-2)));
		overflow-y: auto;
		scrollbar-width: thin;
		overscroll-behavior: contain;
	}

	.models > .hint, .models :global([role='status']) {
		display: block;
		padding: var(--space-3);
	}

	.name {
		flex: 1;
		min-width: 0;
	}

	.selected {
		font-weight: 500;
	}

	.hint {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.models .name + .hint {
		max-width: 50%;
		text-align: right;
	}

	section {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		padding: var(--space-4);
		border-top: var(--border-width) solid var(--border);
	}

	.models + section {
		margin-top: var(--space-2);
	}

	section:last-child {
		padding-bottom: var(--space-2);
	}

	.fold, .infinity {
		height: var(--space-6);
		width: var(--space-10);
		font-size: var(--font-size-lg);
		line-height: var(--space-6);
	}

	.row {
		flex-wrap: wrap;
	}

	.row :global(.segmented) {
		--control-min: max(var(--space-10), var(--font-size-xl));
		--target-min: max(calc(var(--control-min) + var(--space-2)), var(--tree-row));
		min-width: 48%;
		max-width: 100%;
	}
</style>
