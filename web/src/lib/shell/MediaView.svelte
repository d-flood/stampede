<script lang="ts">
	import { onMount } from 'svelte';
	import { projectUrl } from '#lib/host.ts';
	import type { Device } from '#lib/device.svelte.ts';
	import { mediaKind, type OpenFile } from '#lib/files.svelte.ts';
	import { isDark } from '#lib/scheme.svelte.ts';
	import { painted } from '#lib/paint.svelte.ts';
	import Toolbar from '#lib/ui/Toolbar.svelte';

	let { file, device, active }: { file: OpenFile; device: Device; active: boolean } = $props();
	let player = $state<HTMLMediaElement>();
	let revision = $state(0);
	let note = $state<string>();
	const kind = $derived(mediaKind(file.path));
	let previousSrc: string | undefined;
	let position = 0;

	onMount(() => device.listen({
		message: (message) => {
			if (message.type === 'hello' || (message.type === 'fs.changed' && message.projectId === file.projectId
				&& message.paths.some((path) => file.path === path || file.path.startsWith(`${path}/`)))) revision++;
		}
	}));

	$effect(() => {
		const element = player;
		if (!active || !element) return;
		const path = file.path;
		const src = projectUrl(file.projectId, `media?${new URLSearchParams({ path, revision: String(revision) })}`);
		const controller = new AbortController();
		if (previousSrc !== src) position = 0;
		previousSrc = src;
		note = undefined;
		const ready = () => {
			file.deleted = false;
			if (position > 0) element.currentTime = position;
			painted(file.id);
		};
		const failed = async () => {
			note = 'Unable to play this file. The format or codec may not be supported by your browser.';
			painted(file.id);
			try {
				const response = await fetch(projectUrl(file.projectId, `file?${new URLSearchParams({ path })}`),
					{ method: 'HEAD', signal: controller.signal });
				if (!controller.signal.aborted) file.deleted = response.status === 404;
			} catch {}
		};
		element.addEventListener('loadedmetadata', ready);
		element.addEventListener('error', failed);
		element.src = src;
		return () => {
			controller.abort();
			position = element.currentTime;
			element.removeEventListener('loadedmetadata', ready);
			element.removeEventListener('error', failed);
			element.pause();
			element.removeAttribute('src');
			element.load();
		};
	});
</script>

<div class="media" role="tabpanel" hidden={!active}>
	<Toolbar projectId={file.projectId} path={file.path} deleted={file.deleted} />
	<div class="preview" style:color-scheme={isDark() ? 'dark' : 'light'}>
		{#if kind === 'video'}
			<video bind:this={player} controls playsinline preload="metadata" aria-label={file.name}></video>
		{:else}
			<audio bind:this={player} controls preload="metadata" aria-label={file.name}></audio>
		{/if}
		{#if note}<p role="alert">{note}</p>{/if}
	</div>
</div>

<style>
	.media {
		display: flex;
		flex-direction: column;
		height: 100%;
	}

	.media[hidden] {
		display: none;
	}

	.preview {
		flex: 1;
		min-height: 0;
		min-width: 0;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: var(--space-3);
		padding: var(--space-4);
		overflow: auto;
	}

	video, audio {
		display: block;
		width: 100%;
		max-height: 100%;
		min-height: 0;
		object-fit: contain;
	}

	audio {
		max-width: var(--measure);
	}

	p {
		margin: 0;
		color: var(--muted-fg);
		text-align: center;
	}
</style>
