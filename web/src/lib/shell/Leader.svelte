<script lang="ts">
	import { leader, rigs, runsOn, type Rig } from '#lib/config.svelte.ts';
	import { form } from '#lib/form.ts';
	import { supports } from '#lib/host-features.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { chord, followup, frameShortcuts, shortcut, type Command, type Pending } from '#lib/shell/shortcuts.ts';
	import FloatingBar from '#lib/ui/FloatingBar.svelte';
	import Kbd from '#lib/ui/Kbd.svelte';
	import { onMount } from 'svelte';

	type Props = { host?: string; ontab(index: number): void; onnew(): void; onterminal(): void; onfiles(): void; onsearch(): void; onclose(target: Element | null): void; ondrawer(): void; onpalette(): void; onrig(rig: Rig): void; onsplit(): void; onnext(): void };

	let { host, ontab, onnew, onterminal, onfiles, onsearch, onclose, ondrawer, onpalette, onrig, onsplit, onnext }: Props = $props();

	const modifiers = ['Control', 'Shift', 'Alt', 'AltGraph', 'Meta'];
	let pending = $state<Pending>();

	const shortcuts = $derived(rigs().filter((rig) => rig.shortcut && runsOn(host, rig.agent)));
	const prefix = $derived(chord(leader()));

	onMount(() => frameShortcuts(run));

	function run(command: Command, target: Element | null) {
		if (target?.closest('dialog[open], [role="dialog"], [role="alertdialog"], [role="menu"]')) return;
		switch (command) {
			case 'new': return onnew();
			case 'close': return onclose(target);
			case 'palette': return onpalette();
			case 'drawer': return ondrawer();
			case 'leader': pending = 'leader'; return;
			case 'rig':
				if (shortcuts.length) pending = 'rig';
				return;
			case 'next': return onnext();
			case 'split':
				if (form() === 'desktop') onsplit();
				return;
			case 'files': return onfiles();
			case 'search': return onsearch();
			case 'terminal':
				if (supports(hostInfo(host), 'terminals')) onterminal();
				return;
			default: {
				if ('tab' in command) return ontab(command.tab);
				const rig = typeof command.rig === 'number' ? rigs()[command.rig] : shortcuts.find((rig) => rig.shortcut === command.rig);
				if (rig && runsOn(host, rig.agent)) onrig(rig);
			}
		}
	}

	// Capture before the Terminal and editor consume the keys.
	function keydown(event: KeyboardEvent) {
		if (event.isComposing || event.defaultPrevented) return;
		const command = pending ? followup(pending, event.key) : shortcut(event, prefix);
		if (!command && !pending) return;
		event.preventDefault();
		event.stopPropagation();
		if (event.repeat || (pending && modifiers.includes(event.key))) return;
		pending = undefined;
		if (command) run(command, event.target instanceof Element ? event.target : null);
	}
</script>

<svelte:window onkeydowncapture={keydown} onblur={() => (pending = undefined)} />

{#if pending}
	<FloatingBar role="status">
		{#if pending === 'leader'}
			<span><Kbd>1</Kbd>–<Kbd>9</Kbd> Tab</span>
			<span><Kbd>p</Kbd> Palette</span>
			<span><Kbd>n</Kbd> Next</span>
			{#if form() === 'desktop'}<span><Kbd>s</Kbd> Split</span>{/if}
			{#if shortcuts.length}<span><Kbd>r</Kbd> Rig</span>{/if}
		{:else}
			{#each shortcuts as rig (rig.name)}
				<span><Kbd>{rig.shortcut}</Kbd> {rig.name}</span>
			{/each}
		{/if}
		<span><Kbd>Esc</Kbd> Cancel</span>
	</FloatingBar>
{/if}

<style>
	span {
		display: inline-flex;
		align-items: center;
		gap: var(--space-1);
		color: var(--muted-fg);
		white-space: nowrap;
	}
</style>
