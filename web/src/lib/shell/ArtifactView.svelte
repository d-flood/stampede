<script lang="ts">
	import ScriptError from '#lib/chat/ScriptError.svelte';
	import type { Device } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import { painted } from '#lib/paint.svelte.ts';
	import type { OpenArtifact } from '#lib/open-artifact.svelte.ts';
	import { frameClose } from '#lib/shell/frame-close.ts';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import { onMount } from 'svelte';
	import ArrowClockwise from '~icons/ph/arrow-clockwise';
	import ArrowSquareOut from '~icons/ph/arrow-square-out';
	import DotsThree from '~icons/ph/dots-three';

	let { artifact, device, onclose, onerror }: { artifact: OpenArtifact; device: Device; onclose(): void; onerror?: (message: string) => void } = $props();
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
		painted(artifact.id);
		return device.listen({
			message(message) {
				if (message.type === 'hello' && started) open(true);
				else if (message.type === 'fs.changed' && message.projectId === artifact.projectId && message.paths.some(touches)) {
					if (started && !src) open();
					else changes++;
				}
			}
		});
	});

	function touches(path: string) {
		return path === artifact.path || path.startsWith(`${artifact.path}/`) || artifact.path.startsWith(`${path}/`);
	}

	async function request(url: string, method: string, body: object) {
		const response = await fetch(url, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ projectId: artifact.projectId, path: artifact.path, ...body }) });
		if (!response.ok) throw new Error(await response.text());
		return response;
	}

	async function open(reload = false) {
		try {
			const opened: { url: string; internet: boolean; title?: string } = await (await request('/api/artifacts', 'POST', {})).json();
			if (reload && opened.url === src) changes++;
			({ url: src, internet } = opened);
			artifact.title = opened.title;
			error = '';
		} catch (cause) {
			error = cause instanceof Error ? cause.message : 'Cannot open Artifact.';
		}
	}

	async function allow(allowed: boolean) {
		internet = allowed;
		try {
			await request('/api/artifacts/internet', 'PUT', { allowed });
			error = '';
			changes++;
		} catch (cause) {
			internet = !allowed;
			error = cause instanceof Error ? cause.message : 'Cannot change internet access.';
		}
	}
</script>

<section class="artifact" aria-label={artifact.name} bind:clientWidth={width}>
	<div class="heading">
		<div class="title" title={artifact.path}>{artifact.name}</div>
		<div class="controls">
			{#if form() === 'desktop'}
				<label for="{id}-internet">Allow internet</label>
				<Toggle id="{id}-internet" disabled={!src} bind:checked={() => internet, allow} />
			{/if}
			<IconButton label="Reload Artifact" onclick={() => (src ? changes++ : open())}><ArrowClockwise /></IconButton>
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
			<iframe bind:this={frame} {@attach frameClose(onclose)} title={artifact.name} {src} sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-downloads" referrerpolicy="no-referrer"></iframe>
		{/key}
	{/if}
</section>

<style>
	.artifact {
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
