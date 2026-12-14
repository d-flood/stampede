<script module lang="ts">
	import { cached } from '#lib/paint.svelte.ts';

	const loadEmojiPicker = cached(() => import('#lib/shell/EmojiPicker.svelte'));
</script>

<script lang="ts">
	import { onDestroy } from 'svelte';
	import { commitRig, iconSettings } from '#lib/config.svelte.ts';
	import { drawIcon, generateIcon, png, saveIcon, tileColor, type Design } from '#lib/project-icons.ts';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Check from '~icons/ph/check-bold';
	import Smiley from '~icons/ph/smiley';
	import Upload from '~icons/ph/upload-simple';
	import Sparkle from '~icons/ph/sparkle';
	import { basename } from '#lib/paths.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import { projectUrl } from '#lib/host.ts';
	import type { Project } from '#lib/device.svelte.ts';
	import { image, list, type Entry } from '#lib/files.svelte.ts';
	import { monogram } from '#lib/projects.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import Folder from '~icons/ph/folder';

	let { project, onclose }: { project: Project; onclose(): void } = $props();
	let website = $state('');
	let path = $state('');
	let browsing = $state(false);
	let emojis = $state(false);
	let entries = $state<Entry[]>([]);
	let selected = $state<{ blob: Blob; src: string; design?: Design }>();
	const rig = $derived(iconSettings().rig ?? commitRig());
	let hint = $state('');
	let generating = $state(false);
	const controller = new AbortController();
	onDestroy(() => controller.abort());
	let error = $state<string>();
	let busy = $state(false);
	let upload: HTMLInputElement;

	async function run(action: () => Promise<void>) {
		busy = true;
		error = undefined;
		try { await action(); }
		catch (cause) { error = cause instanceof Error ? cause.message : String(cause); }
		finally { busy = false; }
	}

	async function response(result: Response) {
		if (!result.ok) throw new Error(await result.text());
		return result;
	}

	async function select(blob: Blob) {
		if (blob.size > 20 * 1024 * 1024) throw new Error('Choose an image up to 20 MiB.');
		const src = URL.createObjectURL(blob);
		try {
			const img = new Image();
			img.src = src;
			await img.decode().catch(() => { throw new Error('Unable to display this image. Choose another image.'); });
			const scale = Math.min(1, 256 / Math.max(img.naturalWidth, img.naturalHeight));
			const canvas = document.createElement('canvas');
			canvas.width = Math.max(1, Math.round(img.naturalWidth * scale));
			canvas.height = Math.max(1, Math.round(img.naturalHeight * scale));
			const context = canvas.getContext('2d');
			if (!context) throw new Error('Unable to prepare this image.');
			context.drawImage(img, 0, 0, canvas.width, canvas.height);
			await preview(canvas);
		} finally { URL.revokeObjectURL(src); }
	}

	async function browse(directory: string) {
		await run(async () => {
			const found = await list(project.id, directory, true);
			entries = found.filter((entry) => entry.name !== '.git' && (entry.dir || image(entry.path)));
			path = directory;
			browsing = true;
			emojis = false;
		});
	}

	async function selectEmoji(unicode: string, font: string) {
		await run(async () => {
			const canvas = document.createElement('canvas');
			canvas.width = canvas.height = 256;
			const context = canvas.getContext('2d');
			if (!context) throw new Error('Unable to prepare this emoji.');
			context.font = `192px ${font}`;
			const { actualBoundingBoxLeft: left, actualBoundingBoxRight: right, actualBoundingBoxAscent: ascent, actualBoundingBoxDescent: descent } = context.measureText(unicode);
			const scale = Math.min(1, 224 / Math.max(left + right, ascent + descent));
			context.translate(128, 128);
			context.scale(scale, scale);
			context.fillText(unicode, (left - right) / 2, (ascent - descent) / 2);
			await preview(canvas);
			emojis = false;
		});
	}

	async function fetchIcon() {
		await run(async () => {
			const result = await response(await fetch('/api/project-icons/website', {
				method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ url: website })
			}));
			await select(await result.blob());
		});
	}

	async function preview(canvas: HTMLCanvasElement, design?: Design) {
		selected = { blob: await png(canvas), src: canvas.toDataURL('image/png'), design };
	}

	async function generate() {
		generating = true;
		await run(async () => {
			const design = await generateIcon(project.id, false, hint.trim(), controller.signal);
			await preview(drawIcon(design), design);
		});
		generating = false;
	}

	async function save(initials = false) {
		await run(async () => {
			await saveIcon(project.id, initials ? undefined : selected!.blob, selected?.design ? 'generated' : 'image');
			onclose();
		});
	}
</script>

<div class="picker" aria-busy={busy}>
	{#if !emojis && !browsing}
		{#if rig}
			<form onsubmit={(event) => { event.preventDefault(); generate(); }}>
				<label for="icon-hint">Folded-paper icon</label>
				<div class="input-row">
					<TextField id="icon-hint" bind:value={hint} placeholder="Optional subject" disabled={busy} />
					<Button type="submit" disabled={busy} busy={generating}><Sparkle aria-hidden="true" />{selected?.design ? 'Regenerate' : 'Generate'}</Button>
				</div>
				<p class="help">Sends the folder name and your instructions to {rig}.</p>
			</form>
		{:else}
			<p class="help">Add a Rig in Settings to generate icons.</p>
		{/if}
	{/if}
	<form onsubmit={(event) => { event.preventDefault(); fetchIcon(); }}>
		<label for="project-icon-website">Website URL</label>
		<div class="input-row">
			<TextField id="project-icon-website" bind:value={website} placeholder="example.org/project/" autocomplete="url" inputmode="url" disabled={busy} />
			<Button type="submit" disabled={busy || !website.trim()}>Fetch icon</Button>
		</div>
	</form>
	<div class="sources">
		<Button variant="outline" aria-label="Choose emoji…" disabled={busy} onclick={() => { emojis = !emojis; browsing = false; }} aria-expanded={emojis}><Smiley />Emoji…</Button>
		<Button variant="outline" aria-label="Choose from project…" disabled={busy} onclick={() => {
			if (browsing) browsing = false;
			else browse('');
		}} aria-expanded={browsing}><Folder />Project…</Button>
		<Button variant="outline" aria-label="Upload image…" disabled={busy} onclick={() => upload.click()}><Upload />Upload…</Button>
		<input bind:this={upload} type="file" accept="image/*,.ico,.svg" hidden onchange={() => {
			const file = upload.files?.[0];
			if (file) run(() => select(file));
			upload.value = '';
		}} />
	</div>
	{#if emojis}
		<div inert={busy}>
			{#await loadEmojiPicker()}
				<p role="status">Loading emoji…</p>
			{:then { default: EmojiPicker }}
				<EmojiPicker onselect={selectEmoji} />
			{:catch}
				<p class="error" role="alert">Unable to load emoji. Close the emoji browser and try again.</p>
			{/await}
		</div>
	{/if}
	{#if browsing}
		<section aria-label="Project images">
			<div class="directory">
				<strong>{path || basename(project.path, projectHost(project.id))}</strong>
				{#if path}<Button disabled={busy} onclick={() => browse(path.split('/').slice(0, -1).join('/'))}>Up</Button>{/if}
			</div>
			<div class="files">
				{#each entries as entry (entry.path)}
					<Card disabled={busy} title={entry.path} onclick={() => {
						if (entry.dir) browse(entry.path);
						else run(async () => {
							const result = await response(await fetch(projectUrl(project.id, `image?${new URLSearchParams({ path: entry.path })}`)));
							await select(await result.blob());
						});
					}}>
						<span class="file">
							{#if entry.dir}<Folder />{:else}<img src={projectUrl(project.id, `image?${new URLSearchParams({ path: entry.path })}`)} alt="" loading="lazy" />{/if}
							<span>{entry.name}</span>
						</span>
					</Card>
				{/each}
				{#if !entries.length}<p>No images or folders here.</p>{/if}
			</div>
		</section>
	{/if}
	{#if busy && !generating}<p role="status">Working…</p>{/if}
	{#if error}<p class="error" role="alert">{error}</p>{/if}
	{#if selected}
		<div class="preview">
			<img src={selected.src} alt="Selected project icon" />
			{#if selected.design}
				{@const design = selected.design}
				<div class="colors" role="group" aria-label="Icon color">
					{#each [1, 2, 3, 4, 5, 6] as color}
						<IconButton label={'Color ' + color} pressed={design.color === color} disabled={busy} onclick={() => run(async () => {
							const tinted = { ...design, color };
							await preview(drawIcon(tinted), tinted);
						})}>
							<span class="swatch" style:background={tileColor(color)}>
								{#if design.color === color}<Check aria-hidden="true" />{/if}
							</span>
						</IconButton>
					{/each}
				</div>
			{:else}
				<span>Preview</span>
			{/if}
		</div>
	{/if}
	<div class="actions">
		<span class="initials"><Button variant="ghost" disabled={busy} onclick={() => save(true)}>Use initials ({monogram(project.path, projectHost(project.id))})</Button></span>
		<Button variant="outline" disabled={busy && !generating} onclick={onclose}>Cancel</Button>
		<Button variant="primary" disabled={busy || !selected} onclick={() => save()}>Save</Button>
	</div>
</div>

<style>
	.picker, form { display: flex; flex-direction: column; gap: var(--space-3); }
	form { gap: var(--space-1); }
	.picker { container-type: inline-size; padding-top: var(--space-2); gap: var(--space-4); }
	label { font-weight: 500; }
	.input-row, .sources { display: grid; gap: var(--space-2); }
	.input-row { grid-template-columns: minmax(0, 1fr) auto; }
	.sources { grid-template-columns: repeat(3, 1fr); }
	.directory, .preview, .actions { display: flex; align-items: center; gap: var(--space-2); }
	.actions { flex-wrap: wrap; }
	.initials { margin-right: auto; }
	@container (width < 22rem) {
		.sources :global(svg) { display: none; }
		.input-row { grid-template-columns: 1fr; }
	}
	.help { font-size: var(--font-size-sm); overflow-wrap: anywhere; }
	.colors {
		display: grid;
		grid-template-columns: repeat(6, var(--target-min));
		gap: var(--space-1);
	}
	@container (width < 24rem) {
		.colors { grid-template-columns: repeat(3, var(--target-min)); }
	}
	.swatch {
		display: grid;
		place-items: center;
		width: var(--space-6);
		height: var(--space-6);
		border-radius: var(--radius-pill);
		box-shadow: 0 0 0 var(--border-width) var(--border-strong);
		color: var(--light-bg);
	}
	.colors .swatch :global(svg) { font-size: var(--font-size-sm); }
	.directory { justify-content: space-between; min-height: var(--target-min); }
	strong { min-width: 0; overflow-wrap: anywhere; }
	.files {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(5rem, 1fr));
		gap: var(--space-2);
		max-height: 35dvh;
		overflow-y: auto;
		padding: var(--space-1);
	}
	.file {
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
	}
	.file span { width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--font-size-sm); }
	.file img, .file :global(svg) { width: 3rem; height: 3rem; object-fit: contain; }
	p { margin: 0; color: var(--muted-fg); }
	.files p { grid-column: 1 / -1; }
	.error { color: var(--ansi-1); overflow-wrap: anywhere; }
	.preview img { flex: none; width: calc(2 * var(--space-10)); height: calc(2 * var(--space-10)); object-fit: contain; border-radius: var(--radius-md); background: var(--surface-3); }
	.actions { justify-content: flex-end; margin-top: var(--space-2); }
</style>
