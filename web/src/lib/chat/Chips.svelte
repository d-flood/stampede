<script lang="ts">
	import ModelSettings from '#lib/chat/ModelSettings.svelte';
	import { agentNames, logos } from '#lib/chat/sessions.ts';
	import type { Agent } from '#lib/config.svelte.ts';
	import { chosen, type Choice, type Setting, type Settings } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import Chip from '#lib/ui/Chip.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Popover from '#lib/ui/Popover.svelte';
	import type { Snippet } from 'svelte';
	import CaretDown from '~icons/ph/caret-down';
	import ShieldCheck from '~icons/ph/shield-check';

	type Props = {
		agent: Agent;
		anchor?: HTMLElement;
		settings: Settings;
		ready: boolean;
		choices: Record<Setting, Choice[]>;
		mark?: boolean;
		children?: Snippet;
		onrun(setting: Setting, value: string): void;
	};

	let { agent, anchor, settings, ready, choices, mark = true, children, onrun }: Props = $props();
	let open = $state(false);
	const id = $props.id();
	const Logo = $derived(logos[agent]);
	const tuning = ['model', 'effort', 'speed', 'ultracode'] as const;
	const value = (setting: Setting) => chosen(setting, settings, choices);
	const label = (setting: Setting) => choices[setting].find((choice) => choice.value === value(setting))?.label ?? value(setting) ?? 'Default';
	const pending = (setting: Setting) => !!settings.pending?.includes(setting);
	const later = $derived(tuning.some(pending));
	const parts = $derived(tuning.filter((setting) => {
		if (setting === 'speed' || setting === 'ultracode') return choices[setting].length && value(setting) !== choices[setting][0].value;
		return !!settings[setting];
	}));
	const part = (setting: Setting) => setting === 'ultracode' ? `ultracode ${label(setting)}` : setting === 'effort' && label(setting) === 'xhigh' ? 'Extra high' : label(setting);
	const modes = $derived(choices.mode.map((choice) => ({
		label: choice.label.replace(/^./, (first) => first.toUpperCase()),
		hint: choice.detail,
		checked: choice.value === settings.mode,
		onselect: () => onrun('mode', choice.value)
	})));
</script>

<span hidden {id}>{agentNames[agent]}</span>
<div class="chips" class:phone={form() === 'phone'}>
	{#if parts.length}
		<Popover {anchor} bind:open label="Model and effort" side="top" width="23rem" flush>
			{#snippet trigger(props)}
				<Chip
					{...props}
					variant="ghost"
					pending={later}
					aria-label="Model: {parts.map(part).join(' ')}{later ? ', next turn' : ''}"
					aria-describedby={id}
					title={[agentNames[agent], ...parts.map(part), ...(later ? ['Next turn'] : [])].join(' · ')}
				>
					{#if mark}<span class="agent" aria-hidden="true"><Logo /></span>{/if}
					<span class="label">
						{#each parts as setting, index}
							<span class:detail={index > 0}>
								{#if index}{' · '}{/if}
								{#if setting === 'effort' && settings.effort === 'persistent' && agent === 'codex'}
									∞<span class="suffix">{' '}persistent</span>
								{:else if setting === 'model' && agent === 'claude-code'}
									{part(setting).replace(/^Claude\s+/i, '')}
								{:else if setting === 'effort'}
									{part(setting).replace(/^./, (first) => first.toUpperCase())}
								{:else}
									{part(setting)}
								{/if}
							</span>
						{/each}
					</span>
					<span class="caret"><CaretDown aria-hidden="true" /></span>
				</Chip>
			{/snippet}
			<ModelSettings {agent} {settings} {choices} {ready} {onrun} onclose={() => (open = false)} />
		</Popover>
	{:else if mark}
		<span class="agent" role="img" aria-label={agentNames[agent]} title={agentNames[agent]}><Logo /></span>
	{/if}
	<span class="space"></span>
	{#if settings.mode}
		<Menu side="top" align="end" items={modes} loading={modes.length ? undefined : 'Loading modes…'}>
			{#snippet trigger(props)}
				<Chip
					{...props}
					variant="ghost"
					pending={pending('mode')}
					aria-label="Mode: {label('mode')}{pending('mode') ? ', next turn' : ''}"
					title="Permission mode · {label('mode')}{pending('mode') ? ' · Next turn' : ''}"
				>
					<ShieldCheck aria-hidden="true" />
					<span class="label detail">{label('mode')}</span>
				</Chip>
			{/snippet}
		</Menu>
	{/if}
	{#if children}<span class="end">{@render children()}</span>{/if}
</div>

<style>
	.chips {
		display: flex;
		flex: 1;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
		font-size: var(--font-size-sm);
		container-type: inline-size;
	}

	.space {
		flex: 1;
	}

	.chips :global(.chip) {
		gap: var(--space-2);
		border-radius: var(--radius-md);
	}

	.chips :global(.chip[aria-haspopup='menu']) {
		flex-shrink: 0;
		max-width: 40%;
	}

	.end,
	.agent,
	.caret {
		display: inline-flex;
		flex: none;
		align-items: center;
	}

	.agent {
		font-size: var(--font-size-lg);
	}

	.label {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		color: var(--color-fg);
		font-weight: 600;
	}

	.detail {
		color: var(--muted-fg);
		font-weight: 400;
	}

	.label::first-letter {
		text-transform: uppercase;
	}

	.caret :global(svg) {
		width: 0.85em;
		height: 0.85em;
	}

	@container (width < 24rem) {
		.suffix {
			display: none;
		}
	}

	@container (width < 16rem) {
		.caret {
			display: none;
		}
	}

	.phone {
		--target-min: var(--control-min);
		padding: 0 var(--space-1);
	}
</style>
