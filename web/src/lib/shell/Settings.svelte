<script lang="ts" module>
	export { openSettings } from '#lib/shell/settings-state.svelte.ts';
</script>

<script lang="ts">
	import type { Agent } from '#lib/config.svelte.ts';
	import type { Device } from '#lib/device.svelte.ts';
	import type { Update } from '#lib/git.ts';
	import { form } from '#lib/form.ts';
	import { loadSettingsDialog } from '#lib/shell/lazy.ts';
	import { settingsState } from '#lib/shell/settings-state.svelte.ts';
	import { toolkit } from '#lib/toolkit.svelte.ts';
	import { desktop } from '#lib/work-update.svelte.ts';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Gear from '~icons/ph/gear';

	let { update, running, restartBlocked, installDesktop, device, projectId, ondeletehost, onstageterminal }: { update?: Update; restartBlocked?: () => string; installDesktop?: (agents: Agent[]) => void; running?: { version: string; released: boolean; bundled?: boolean }; device?: Device; projectId?: string; ondeletehost?: (id: string) => void; onstageterminal?: (terminalId: string) => void } = $props();

	let mounted = $state(false);
	$effect(() => {
		if (settingsState.open) mounted = true;
	});

	const phone = $derived(form() === 'phone');
	const source = $derived(update?.kind === 'source' ? update : undefined);
	const release = $derived(update?.kind === 'release' ? update : undefined);
	const updates = $derived((toolkit()?.filter((entry) => entry.installed && entry.work) ?? []).filter((entry) => entry.work?.update));
	const offer = $derived(desktop.offer);
	const shown = $derived([source?.head ?? release?.version, offer && 'work-' + offer.version, ...updates.map((entry) => entry.agent + entry.work?.update)].filter(Boolean).join('/') || undefined);
	const notice = $derived(updates.length ? 'Updates available' : offer ? 'Stampede Work update available' : 'Stampede update available');
	const unseen = $derived(shown !== undefined && shown !== settingsState.seen);
</script>

<IconButton label={unseen ? `Settings, ${notice}` : 'Settings'} title={unseen ? notice : undefined} aria-haspopup="dialog" aria-expanded={settingsState.open} onclick={() => ((settingsState.open = true), phone && (settingsState.chosen = undefined))}>
	<span class="gear"><Gear />{#if unseen}<span class="dot"></span>{/if}</span>
</IconButton>

{#if mounted}
	{#await loadSettingsDialog() then { default: SettingsDialog }}
		<SettingsDialog bind:open={settingsState.open} bind:chosen={settingsState.chosen} {update} {running} {restartBlocked} {installDesktop} {device} {projectId} {ondeletehost} {onstageterminal} />
	{/await}
{/if}

<style>
	.gear {
		position: relative;
		display: inline-grid;
	}

	.dot {
		position: absolute;
		top: -1px;
		right: -2px;
		width: 6px;
		height: 6px;
		border-radius: 50%;
		background: var(--accent);
	}
</style>
