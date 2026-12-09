<script lang="ts">
	import { builtins, describe, filterChoices, offered } from '#lib/chat/commands.ts';
	import { agentNames, templates, type Agent } from '#lib/config.svelte.ts';
	import { chosen, type Builtin, type Capabilities, type Choice, type Setting, type Settings } from '#lib/device.svelte.ts';
	import ListItem from '#lib/ui/ListItem.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import Suggestions from '#lib/ui/Suggestions.svelte';

	type Props = {
		text: string;
		projectId: string;
		agent: Agent;
		settings: Settings;
		capabilities: Capabilities;
		choices: Record<Setting, Choice[]>;
		working: boolean;
		cloud?: boolean;
		/** The Chat is in the Drawer, so it has no Project. */
		drawer?: boolean;
		replace(text: string): void;
		onrun(command: Builtin, value?: string | number): void;
	};

	type Row = {
		key: string;
		label: string;
		detail?: string;
		choices?: Choice[];
		current?: string;
		disabled?: boolean;
		choose(): void;
	};

	let { text, projectId, agent, settings, capabilities, choices, working, cloud = false, drawer = false, replace: replaceText, onrun }: Props = $props();
	/** Templates that need a Project on the Home Host. */
	const homeOnly = ['create-epic', 'cloud-setup'];
	let browsing = $state<string>();
	const query = $derived(browsing === text ? '/' : text);
	const typed = $derived(query.match(/^\/(\S*)$/)?.[1]);

	function replace(next: string) {
		browsing = undefined;
		replaceText(next);
	}

	function run(command: Builtin, value?: string | number) {
		onrun(command, value);
		replace('');
	}

	function now(command: 'compact' | 'rewind'): Row {
		const later = working ? 'after this turn' : describe(command, capabilities);
		return { key: `/${command}`, label: `/${command}`, detail: later, disabled: working, choose: () => run(command) };
	}

	const groups = $derived.by((): { heading: string; rows: Row[] }[] => {
		const picking = query.match(/^\/(model|effort|speed|ultracode|mode) ([^\n]*)$/);
		if (picking) {
			const setting = picking[1] as Setting;
			const current = chosen(setting, settings, choices);
			const matching = filterChoices(choices[setting], picking[2]);
			const rows = matching.map((choice) => ({
				key: choice.value,
				label: choice.label,
				detail: choice.value !== current ? (choice.detail ?? '') : settings.pending?.includes(setting) ? 'next turn' : 'current',
				choose: () => run(setting, choice.value)
			}));
			return [{ heading: `/${setting}`, rows }];
		}
		if (typed === undefined) return [];
		const model = choices.model.find((choice) => choice.value === settings.model);
		const usable = templates(projectId).filter(({ name }) => (!cloud && !drawer) || !homeOnly.includes(name));
		const stampede: Row[] = [
			{ key: '/effort', label: '/effort', choices: choices.effort, current: settings.effort, choose: () => replace('/effort ') },
			{ key: '/model', label: '/model', detail: model?.label ?? settings.model ?? '', choose: () => replace('/model ') },
			...(['speed', 'ultracode'] as const).filter((setting) => offered(setting, choices)).map((setting) => ({
				key: `/${setting}`,
				label: `/${setting}`,
				choices: choices[setting],
				current: chosen(setting, settings, choices),
				choose: () => replace(`/${setting} `)
			})),
			{ key: '/mode', label: '/mode', choices: choices.mode, current: settings.mode, choose: () => replace('/mode ') },
			...(['compact', 'rewind'] as const).filter((command) => builtins(capabilities).includes(command)).map(now),
			...(builtins(capabilities).includes('btw') ? [{ key: '/btw', label: '/btw', detail: describe('btw', capabilities), choose: () => replace('/btw ') }] : []),
			...usable.map(({ name, description }) => ({ key: `/${name}`, label: `/${name}`, detail: description, choose: () => replace(`/${name} `) }))
		];
		const taken = [...builtins(capabilities), ...usable.map((template) => template.name)];
		const commands = capabilities.commands.filter((command) => !taken.includes(command.name));
		const own = commands.map((command) => ({
			key: `/${command.name}`,
			label: `/${command.name}`,
			detail: command.hint || command.description,
			choose: () => replace(`/${command.name} `)
		}));
		const matching = (rows: Row[]) => {
			const prefixed = rows.filter((row) => row.label.startsWith(`/${typed}`));
			return [...prefixed, ...rows.filter((row) => !prefixed.includes(row) && row.label.includes(typed))];
		};
		return [
			{ heading: 'Stampede', rows: matching(stampede) },
			{ heading: `From ${agentNames[agent]}`, rows: matching(own) }
		].filter((group) => group.rows.length);
	});

	const rows: Row[] = $derived(groups.flatMap((group) => group.rows));
	let highlighted = $state<string>();
	const highlight = $derived.by(() => {
		const hovered = rows.findIndex((row) => row.key === highlighted);
		return hovered >= 0 ? hovered : Math.max(0, rows.findIndex((row) => row.label.startsWith(`/${typed}`)));
	});
	let dismissed = $state<string>();
	const open = $derived(rows.length > 0 && dismissed !== text);

	export function isOpen() {
		return open;
	}

	export function toggle() {
		if (open) dismissed = text;
		else {
			browsing = text;
			dismissed = undefined;
		}
	}

	export function key(event: KeyboardEvent) {
		if (!open) return;
		if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
			highlighted = rows[(highlight + (event.key === 'ArrowDown' ? 1 : rows.length - 1)) % rows.length].key;
		} else if ((event.key === 'Enter' || event.key === 'Tab') && !event.shiftKey) {
			if (!rows[highlight].disabled) rows[highlight].choose();
		} else if (event.key === 'Escape') {
			dismissed = text;
		} else {
			return;
		}
		event.preventDefault();
	}
</script>

{#if open}
	<Suggestions label="Commands">
		{#each groups as group, index (group.heading)}
			{#if index}<div class="separator"></div>{/if}
			<ListLabel>{group.heading}</ListLabel>
			{#each group.rows as row (row.key)}
				<ListItem
					element="button"
					highlighted={rows.indexOf(row) === highlight}
					disabled={row.disabled}
					onpointerenter={() => (highlighted = row.key)}
					onmousedown={(event) => event.preventDefault()}
					onclick={row.choose}
				>
					<span class="label">{row.label}</span>
					<span class="detail">
						{#if row.choices}
							{#each row.choices as choice, at (choice.value)}
								{#if at}·{/if}
								{#if choice.value === row.current}<strong>{choice.label}</strong>{:else}{choice.label}{/if}
							{/each}
						{:else}
							{row.detail}
						{/if}
					</span>
				</ListItem>
			{/each}
		{/each}
	</Suggestions>
{/if}

<style>

	.separator {
		margin: var(--space-1) 0;
		border-top: var(--border-width) solid var(--border);
	}

	.label {
		flex: none;
		font-family: var(--font-mono);
		font-size: var(--font-size-md);
	}

	.detail {
		min-width: 0;
		margin-left: auto;
		padding-left: var(--space-2);
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.detail strong {
		color: var(--color-fg);
	}
</style>
