<script lang="ts">
	import ScriptError from '#lib/chat/ScriptError.svelte';
	import type { Device } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import { painted } from '#lib/paint.svelte.ts';
	import type { OpenSite } from '#lib/site.svelte.ts';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import { onMount } from 'svelte';
	import ArrowClockwise from '~icons/ph/arrow-clockwise';
	import ArrowSquareOut from '~icons/ph/arrow-square-out';
	import DotsThree from '~icons/ph/dots-three';

	let { site, device, onerror }: { site: OpenSite; device: Device; onerror?: (message: string) => void } = $props();
	const id = $props.id();
	let frame = $state<HTMLIFrameElement>();
	let src = $state('');
	let internet = $state(false);
	let error = $state('');
	let changes = $state(0);
	let width = $state(0);
	let applied = 0;
	let started = false;
	// Hold reloads while hidden: a frame loaded without layout measures everything as zero.
	const revision = $derived.by(() => (width ? (applied = changes) : applied));

	$effect(() => {
		if (!width || started) return;
		started = true;
		open();
	});

	onMount(() => {
		painted(site.id);
		return device.listen({
			message(message) {
				if (message.type === 'hello' && started) open(true);
				else if (message.type === 'fs.changed' && message.projectId === site.projectId && message.paths.some(touches)) changes++;
			}
		});
	});

	function touches(path: string) {
		return path === site.path || path.startsWith(`${site.path}/`) || site.path.startsWith(`${path}/`);
	}

	async function request(url: string, method: string, body: object) {
		const response = await fetch(url, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ projectId: site.projectId, path: site.path, ...body }) });
		if (!response.ok) throw new Error(await response.text());
		return response;
	}

	async function open(reload = false) {
		try {
			const opened: { url: string; internet: boolean; title?: string } = await (await request('/api/sites', 'POST', {})).json();
			if (reload && opened.url === src) changes++;
			({ url: src, internet } = opened);
			site.title = opened.title;
			error = '';
		} catch (cause) {
			error = cause instanceof Error ? cause.message : 'Cannot open Site.';
		}
	}

	async function allow(allowed: boolean) {
		internet = allowed;
		try {
			await request('/api/sites/internet', 'PUT', { allowed });
			error = '';
			changes++;
		} catch (cause) {
			internet = !allowed;
			error = cause instanceof Error ? cause.message : 'Cannot change internet access.';
		}
	}
</script>

<section class="site" aria-label={site.name} bind:clientWidth={width}>
	<div class="heading">
		<div class="title" title={site.path}>{site.name}</div>
		<div class="controls">
			{#if form() === 'desktop'}
				<label for="{id}-internet">Allow internet</label>
				<Toggle id="{id}-internet" disabled={!src} bind:checked={() => internet, allow} />
			{/if}
			<IconButton label="Reload Site" onclick={() => (src ? changes++ : open())}><ArrowClockwise /></IconButton>
			<IconButton label="Open in its own window" disabled={!src} onclick={() => window.open(src, '_blank', 'noopener')}><ArrowSquareOut /></IconButton>
			{#if form() === 'phone'}
				<Menu align="end" items={[{ label: 'Allow internet', checked: internet, disabled: !src, onselect: () => allow(!internet) }]}>
					{#snippet trigger(props)}<IconButton {...props} label="More"><DotsThree /></IconButton>{/snippet}
				</Menu>
			{/if}
		</div>
	</div>
	{#if error}<p class="error" role="alert">{error}</p>{/if}
	{#if src}
		<ScriptError --inset="var(--space-3)" {frame} doc={`${src}#${revision}`} {onerror} />
		{#key revision}
			<iframe bind:this={frame} title={site.name} {src} sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-downloads" referrerpolicy="no-referrer"></iframe>
		{/key}
	{/if}
</section>

<style>
	.site {
		display: flex;
		flex-direction: column;
		height: 100%;
		min-width: 0;
	}

	.heading {
		display: flex;
		flex-shrink: 0;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
		padding: var(--space-1) var(--space-1) var(--space-1) var(--space-3);
		border-bottom: var(--border-width) solid var(--border);
		font-size: var(--font-size-sm);
	}

	.title {
		flex: 1 1 0;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.controls {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		margin-left: auto;
	}

	label {
		color: var(--muted-fg);
		white-space: nowrap;
		cursor: pointer;
	}

	iframe {
		display: block;
		flex: 1;
		width: 100%;
		min-height: 0;
		border: 0;
		background: white;
	}

	.error {
		margin: 0;
		padding: var(--space-2) var(--space-3);
		color: var(--ansi-1);
		overflow-wrap: anywhere;
	}
</style>
