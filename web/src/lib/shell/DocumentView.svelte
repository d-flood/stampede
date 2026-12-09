<script lang="ts">
	import { projectUrl } from '#lib/host.ts';
	import type { Device } from '#lib/device.svelte.ts';
	import { documentKind, download, openWithDefaultApp, RequestError, type OpenFile } from '#lib/files.svelte.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import { painted } from '#lib/paint.svelte.ts';
	import PdfPreview from '#lib/shell/PdfPreview.svelte';
	import SheetPreview from '#lib/shell/SheetPreview.svelte';
	import WordPreview from '#lib/shell/WordPreview.svelte';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Toolbar from '#lib/ui/Toolbar.svelte';
	import { onMount, untrack } from 'svelte';
	import ArrowSquareOut from '~icons/ph/arrow-square-out';
	import DownloadSimple from '~icons/ph/download-simple';

	const LIMIT = 50 * 1024 * 1024;
	const labels = { pdf: 'PDF preview', word: 'Word preview', sheet: 'Sheet preview' };

	let { file, device, active }: { file: OpenFile; device: Device; active: boolean } = $props();
	const kind = $derived(documentKind(file.path));
	let revision = $state(0);
	let data = $state.raw<ArrayBuffer>();
	let status = $state<'loading' | 'parsing' | 'ready' | 'large' | 'failed'>('loading');
	let note = $state('');
	let openError = $state('');
	let fetched: string | undefined;

	onMount(() => device.listen({
		message: (message) => {
			if (message.type === 'hello' || (message.type === 'fs.changed' && message.projectId === file.projectId
				&& message.paths.some((path) => file.path === path || file.path.startsWith(`${path}/`)))) revision++;
		}
	}));

	$effect(() => {
		const key = `${file.path}\n${revision}`;
		if (!active || fetched === key) return;
		const controller = new AbortController();
		untrack(() => load(file.path, controller.signal)).then(() => {
			if (!controller.signal.aborted) fetched = key;
		});
		return () => controller.abort();
	});

	$effect(() => {
		if (active && status !== 'loading' && status !== 'parsing') painted(file.id);
	});

	async function load(path: string, signal: AbortSignal) {
		if (!data) status = 'loading';
		try {
			const response = await fetch(projectUrl(file.projectId, `document?${new URLSearchParams({ path })}`), { signal });
			if (!response.ok) throw new RequestError(response.status, await response.text());
			file.deleted = false;
			let bytes: ArrayBuffer | undefined;
			if (Number(response.headers.get('content-length')) <= LIMIT) bytes = await response.arrayBuffer();
			else response.body?.cancel();
			if (!bytes || bytes.byteLength > LIMIT) {
				data = undefined;
				status = 'large';
				return;
			}
			data = bytes;
			status = 'parsing';
		} catch (error) {
			if (signal.aborted) return;
			if (error instanceof RequestError && error.status === 404) file.deleted = true;
			data = undefined;
			fail(error instanceof Error ? error.message : 'Unable to load this file.');
		}
	}

	function fail(message: string) {
		note = message;
		status = 'failed';
	}

	async function openOutside() {
		openError = '';
		try {
			await openWithDefaultApp(file.projectId, file.path);
		} catch (error) {
			openError = error instanceof Error ? error.message : String(error);
		}
	}
</script>

<div class="document" role="tabpanel" aria-label={kind && labels[kind]} hidden={!active}>
	<Toolbar projectId={file.projectId} path={file.path} deleted={file.deleted}>
		{#if openError}<span class="failed" role="alert" title={openError}>{openError}</span>{/if}
		{#if projectHost(file.projectId).local}
			<IconButton label="Open with default app" title="Open with default app" onclick={openOutside}><ArrowSquareOut /></IconButton>
		{/if}
	</Toolbar>
	<div class="content">
		{#if status === 'large' || status === 'failed'}
			<div class="state">
				<p role="alert">{status === 'large' ? 'Too large to preview' : note}</p>
				<Button onclick={() => download(file.projectId, file.path)}><DownloadSimple aria-hidden="true" />Download</Button>
			</div>
		{:else}
			{#if status !== 'ready'}
				<div class="state"><Loading label="Loading preview…" /></div>
			{/if}
			{#if data}
				<div class="body" hidden={status !== 'ready'}>
					{#if kind === 'pdf'}
						<PdfPreview {data} onready={() => (status = 'ready')} onerror={fail} />
					{:else if kind === 'word'}
						<WordPreview {data} title={file.name} onready={() => (status = 'ready')} onerror={fail} />
					{:else}
						<SheetPreview {data} csv={/\.csv$/i.test(file.path)} onready={() => (status = 'ready')} onerror={fail} />
					{/if}
				</div>
			{/if}
		{/if}
	</div>
</div>

<style>
	.document {
		display: flex;
		flex-direction: column;
		height: 100%;
	}

	.document[hidden] {
		display: none;
	}

	.content {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-height: 0;
	}

	.state {
		display: flex;
		flex: 1;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: var(--space-3);
		padding: var(--space-4);
		text-align: center;
	}

	.state p {
		margin: 0;
		color: var(--muted-fg);
		overflow-wrap: anywhere;
	}

	.body {
		flex: 1;
		min-height: 0;
	}

	.body[hidden] {
		display: none;
	}

	.failed {
		flex: 0 1 auto;
		min-width: 0;
		overflow: hidden;
		color: var(--ansi-1);
		font-size: var(--font-size-sm);
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
