<script lang="ts">
	import { logos } from '#lib/chat/sessions.ts';
	import { agentNames, type Agent } from '#lib/config.svelte.ts';
	import { chosen, type Choice, type Setting, type Settings } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import Chip from '#lib/ui/Chip.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Tooltip from '#lib/ui/Tooltip.svelte';
	import type { Snippet } from 'svelte';
	import CaretDown from '~icons/ph/caret-down';
	import Signal from '~icons/ph/cell-signal-high';

	type Props = {
		agent: Agent;
		settings: Settings;
		ready: boolean;
		choices: Record<Setting, Choice[]>;
		mark?: boolean;
		children?: Snippet;
		onrun(setting: Setting, value: string): void;
	};

	let { agent, settings, ready, choices, mark = true, children, onrun }: Props = $props();

	const id = $props.id();
	const names: Record<Setting, string> = { model: 'Model', effort: 'Effort', speed: 'Speed', ultracode: 'Ultracode', mode: 'Mode' };
	const phone = $derived(form() === 'phone');
	const Logo = $derived(logos[agent]);
	const tuning = ['effort', 'speed', 'ultracode'] as const;
	const optional = (setting: Setting) => setting === 'speed' || setting === 'ultracode';
	const value = (setting: Setting) => chosen(setting, settings, choices);
	const display = (setting: Setting, text: string) => setting === 'effort' && text === 'xhigh' ? 'Extra high' : text;
	const label = (setting: Setting) => display(setting, choices[setting].find((choice) => choice.value === value(setting))?.label ?? value(setting) ?? 'Default');
	const pending = (setting: Setting) => !!settings.pending?.includes(setting);
	const shown = (setting: Setting) => (optional(setting) ? choices[setting].length > 0 && value(setting) !== choices[setting][0].value : !!settings[setting]);
	const persistent = $derived(agent === 'codex' && settings.effort === 'persistent');
	const available = $derived(tuning.filter((setting) => choices[setting].length));
	const groups = $derived<Setting[][]>(!phone && settings.model && available.length ? [['model'], available] : [['model', ...tuning]]);
	const part = (setting: Setting) => setting === 'ultracode' ? `ultracode ${label(setting)}` : label(setting);
	const menu = (setting: Setting) =>
		choices[setting].map((choice) => ({
			label: setting === 'model' ? choice.label : display(setting, choice.label).replace(/^./, (first) => first.toUpperCase()),
			hint: choice.detail,
			checked: choice.value === value(setting),
			onselect: () => onrun(setting, choice.value)
		}));
	const sections = (group: readonly Setting[]) =>
		group
			.filter((setting) => choices[setting].length || (setting === 'model' && ready))
			.map((setting) => ({ heading: pending(setting) ? `${names[setting]} · next turn` : names[setting], items: menu(setting), empty: 'No models available' }));
</script>

<span hidden {id}>{agentNames[agent]}</span>
<div class="chips" class:marked={mark} class:phone class:persistent>
	{#if mark}
		<Tooltip text={agentNames[agent]} delayDuration={0}>
			{#snippet children(props)}
				<span {...props} class="agent" role="img" aria-label={agentNames[agent]}><Logo /></span>
			{/snippet}
		</Tooltip>
	{/if}
	{#each groups as group (group[0])}
		{@const model = group[0] === 'model'}
		{@const parts = group.filter((setting) => shown(setting) || (!model && setting === group[0]))}
		{@const title = model ? [agentNames[agent], ...parts.map(part)] : group.map((setting) => names[setting])}
		{@const later = group.some(pending)}
		{#if parts.length}
			<Menu side="top" items={sections(group)} loading={model && !ready && !choices.model.length ? 'Loading models…' : undefined}>
				{#snippet trigger(props)}
					<Chip
						{...props}
						variant="ghost"
						pending={later}
						aria-label="{names[group[0]]}: {parts.map(part).join(' ')}{later ? ', next turn' : ''}"
						aria-describedby={model ? id : undefined}
						title={later ? 'Takes effect on the next turn' : title.join(' · ')}
					>
						{#if group[0] === 'effort'}<Signal aria-hidden="true" />{/if}
						<span class="label" class:model>
							{#each parts as setting, index}
								<span class:detail={index > 0}>
									{#if index}{' · '}{/if}
									{#if setting === 'effort' && persistent}
										∞<span class="suffix">{' '}{settings.effort}</span>
									{:else}
										{setting === 'model' && agent === 'claude-code' ? part(setting)?.replace(/^Claude\s+/i, '') : part(setting)}
									{/if}
								</span>
							{/each}
						</span>
						<span class="caret"><CaretDown aria-hidden="true" /></span>
					</Chip>
				{/snippet}
			</Menu>
		{/if}
	{/each}
	{#if settings.mode}
		<Menu side="top" items={menu('mode')} loading={choices.mode.length ? undefined : 'Loading modes…'}>
			{#snippet trigger(props)}
				<Chip
					{...props}
					variant="ghost"
					pending={pending('mode')}
					aria-label="Mode: {label('mode')}{pending('mode') ? ', next turn' : ''}"
					title={pending('mode') ? 'Takes effect on the next turn' : undefined}
				>
					<span class="label detail">{label('mode')}{#if !phone}<span class="suffix">{' '}mode</span>{/if}</span>
					<span class="caret"><CaretDown aria-hidden="true" /></span>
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
	}

	.chips.marked:not(.phone) {
		padding-left: var(--space-2);
	}

	.chips.persistent {
		container-type: inline-size;
	}

	.chips :global(.chip) {
		color: var(--color-fg);
	}

	.model {
		font-weight: 600;
	}

	.chips:not(.phone) :global(.chip) {
		flex: 0 1 auto;
	}

	.detail {
		font-weight: 400;
		color: var(--muted-fg);
	}

	.end {
		display: flex;
		flex: none;
		align-items: center;
		margin-left: var(--space-1);
	}

	.agent {
		display: inline-flex;
		flex: none;
		align-items: center;
		/* Pulls the next ghost Chip's padding in, so the glyph reads as its leading icon. */
		margin-right: calc(-1 * var(--space-1));
		font-size: var(--font-size-lg);
	}

	.label {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.label::first-letter {
		text-transform: uppercase;
	}

	.caret {
		display: inline-flex;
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

	.phone {
		--target-min: var(--control-min);
		flex: 1;
		gap: var(--space-2);
		padding: 0 var(--space-1);
	}

	.phone .end {
		margin: 0 0 0 auto;
	}
</style>
