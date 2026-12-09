<script lang="ts">
	import { age } from '#lib/chat/sessions.ts';
	import type { Chat, Device } from '#lib/device.svelte.ts';
	import { copy, create, download, fileKind, fileKinds, list, openWithDefaultApp, recent, remove, upload, RequestError, type Arrangement, type Cursor, type Entry, type FileKind, type Recent } from '#lib/files.svelte.ts';
	import { hostOf } from '#lib/host.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import { letters, split, type Change } from '#lib/git.ts';
	import Rename from '#lib/shell/Rename.svelte';
	import Restore from '#lib/shell/Restore.svelte';
	import Search from '#lib/shell/Search.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Chip from '#lib/ui/Chip.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import TreeRow from '#lib/ui/TreeRow.svelte';
	import { onMount } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import AppWindow from '~icons/ph/app-window';
	import ArrowSquareOut from '~icons/ph/arrow-square-out';
	import ChatCircle from '~icons/ph/chat-circle';
	import ClockCounterClockwise from '~icons/ph/clock-counter-clockwise';
	import Clipboard from '~icons/ph/clipboard';
	import Copy from '~icons/ph/copy';
	import DotsThree from '~icons/ph/dots-three';
	import DownloadSimple from '~icons/ph/download-simple';
	import FilePlus from '~icons/ph/file-plus';
	import FolderPlus from '~icons/ph/folder-plus';
	import PencilSimple from '~icons/ph/pencil-simple';
	import Trash from '~icons/ph/trash';
	import UploadSimple from '~icons/ph/upload-simple';

	type Props = {
		projectId: string;
		device: Device;
		changes: Change[];
		hidden: boolean;
		/** Whether Files is on screen, which the Kinds arrangement waits for before fetching. */
		visible: boolean;
		arrangement: Arrangement;
		/** The Project's open Chats, whose titles a file changed in one leads to. */
		chats: Chat[];
		onarrange(arrangement: Arrangement): void;
		onchat(chatId: string): void;
		onopen(path: string, cursor?: Cursor): void;
		onrename(from: string, to: string): void;
		onsite(path: string): void;
	};

	let { projectId, device, changes, hidden, visible, arrangement, chats, onarrange, onchat, onopen, onrename, onsite }: Props = $props();

	let query = $state('');
	let includeIgnored = $state(false);
	let listings = $state.raw<Record<string, Entry[]>>({});
	let target = $state<Entry>();
	let confirming = $state(false);
	let deleting = $state(false);
	let error = $state('');
	let destination = $state({ path: '', dir: false });
	let naming = $state(false);
	let name = $state('');
	let creating = $state(false);
	let createError = $state('');
	let copied = $state<Entry>();
	let pasting = $state(false);
	let pasteError = $state('');
	let openError = $state('');
	let picker: HTMLInputElement;
	let uploadDirectory = '';
	let uploading = $state(false);
	let uploadStatus = $state('');
	let uploadError = $state('');
	let dropDirectory = $state<string>();
	let renamer: Rename;
	let restorer: Restore;
	let search: Search;
	let treeElement = $state<HTMLDivElement>();
	let focused: Entry | undefined;
	const expanded = new SvelteSet<string>();
	const kinds = $derived(new Map(changes.map((change) => [change.path, change.kind])));
	const marked = $derived(new Set(changes.flatMap(({ path, from }) => [...parents(path), ...parents(from ?? '')])));
	let recents = $state.raw<Recent[]>([]);
	let recentsError = $state(false);
	let stale = true;
	let requests = 0;
	let now = $state(Date.now());
	const collapsed = new SvelteSet<FileKind>();
	const groups = $derived(fileKinds.map((kind) => ({ kind, files: recents.filter((file) => fileKind(file.path) === kind) })).filter(({ files }) => files.length));
	const openChats = $derived(new Set(chats.map(({ id }) => id)));
	const showingKinds = $derived(visible && arrangement === 'kinds');

	onMount(() => {
		load('');
		return device.listen({
			message(message) {
				if (message.type === 'hello') {
					refresh();
					return reload();
				}
				if (message.type === 'snapshots.changed' && message.projectId === projectId) refresh();
				if (message.type !== 'fs.changed' || message.projectId !== projectId) return;
				refresh();
				const parent = (path: string) => path.slice(0, Math.max(path.lastIndexOf('/'), 0));
				// An index.html makes its folder a Site, which the listing of the folder's parent shows.
				const dirs = new Set(message.paths.flatMap((path) => (path === 'index.html' || path.endsWith('/index.html') ? [parent(path), parent(parent(path))] : [parent(path)])));
				for (const dir of dirs) if (dir === '' || expanded.has(dir)) load(dir);
			}
		});
	});

	$effect(() => {
		if (!showingKinds) return;
		if (stale) refresh();
		now = Date.now();
		const timer = setInterval(() => (now = Date.now()), 60_000);
		return () => clearInterval(timer);
	});

	/** Fetches the files by kind when they show, and otherwise leaves the fetch until they do. */
	async function refresh() {
		stale = true;
		if (!showingKinds) return;
		stale = false;
		const request = ++requests;
		try {
			const listed = await recent(projectId);
			if (request !== requests) return;
			recents = listed;
			recentsError = false;
			now = Date.now();
		} catch {
			if (request !== requests) return;
			stale = true;
			recentsError = true;
		}
	}

	function parents(path: string) {
		const parts = path.split('/');
		return parts.slice(1).map((_, index) => parts.slice(0, index + 1).join('/'));
	}

	async function load(path: string) {
		const entries = await list(projectId, path, includeIgnored).catch((error) => {
			if (error instanceof RequestError && error.status === 404) return [];
			throw error;
		});
		listings = { ...listings, [path]: entries };
	}

	export function focusSearch() {
		search.focus();
	}

	function toggle(path: string) {
		if (expanded.delete(path)) return;
		expanded.add(path);
		load(path);
	}

	function reload() {
		for (const path of ['', ...expanded]) load(path);
	}

	function showIgnored() {
		includeIgnored = !includeIgnored;
		reload();
	}

	function confirm(entry: Entry) {
		if (deleting) return;
		target = entry;
		error = '';
		confirming = true;
	}

	function entryItems(entry: Entry, path: string) {
		return [
			...(entry.site && !hostOf(projectId) ? [{ label: 'Open Site', icon: AppWindow, onselect: () => onsite(entry.path) }] : []),
			...(!entry.dir && projectHost(projectId).local ? [{ label: 'Open with default app', icon: ArrowSquareOut, onselect: () => openOutside(entry.path) }] : []),
			{ label: 'Copy', icon: Copy, onselect: () => copyEntry(entry) },
			...(!entry.dir ? [{ label: 'Download', icon: DownloadSimple, onselect: () => download(projectId, entry.path) }] : []),
			...creationItems(entry.dir ? entry.path : path),
			...(!entry.dir ? [{ label: 'Restore…', icon: ClockCounterClockwise, onselect: () => restorer.start(entry.path) }] : []),
			{ label: 'Rename', icon: PencilSimple, onselect: () => renamer.start(entry.path, entry.dir) },
			{ label: 'Delete', icon: Trash, onselect: () => confirm(entry) }
		];
	}

	function creationItems(path: string) {
		return [
			{ label: 'New File', icon: FilePlus, onselect: () => startCreate(path, false) },
			{ label: 'New Directory', icon: FolderPlus, onselect: () => startCreate(path, true) },
			{ label: 'Upload Files…', icon: UploadSimple, disabled: uploading, onselect: () => chooseUpload(path) },
			{ label: 'Paste', icon: Clipboard, disabled: !copied || pasting, onselect: () => paste(path) }
		];
	}

	async function openOutside(path: string) {
		openError = '';
		try {
			await openWithDefaultApp(projectId, path);
		} catch (cause) {
			openError = cause instanceof Error ? cause.message : String(cause);
		}
	}

	function chooseUpload(path: string) {
		uploadDirectory = path;
		picker.click();
	}

	function picked() {
		const files = Array.from(picker.files ?? []);
		picker.value = '';
		uploadFiles(uploadDirectory, files);
	}

	async function uploadFiles(directory: string, files: File[], errors: string[] = []) {
		if (uploading || (!files.length && !errors.length)) return;
		uploading = true;
		uploadError = '';
		try {
			for (const [index, file] of files.entries()) {
				uploadStatus = `Uploading ${index + 1} of ${files.length}…`;
				try {
					await upload(projectId, directory ? `${directory}/${file.name}` : file.name, file);
				} catch (cause) {
					errors.push(`${file.name}: ${cause instanceof Error ? cause.message : String(cause)}`);
				}
			}
			if (directory) expanded.add(directory);
			reload();
		} finally {
			uploadError = errors.join('\n');
			uploadStatus = '';
			uploading = false;
		}
	}

	function dropDestination(event: DragEvent) {
		return event.target instanceof Element ? event.target.closest<HTMLElement>('[data-upload-directory]')?.dataset.uploadDirectory ?? '' : '';
	}

	function dragover(event: DragEvent) {
		if (!event.dataTransfer?.types.includes('Files')) return;
		event.preventDefault();
		const allowed = !uploading && !query;
		event.dataTransfer.dropEffect = allowed ? 'copy' : 'none';
		dropDirectory = allowed ? dropDestination(event) : undefined;
	}

	function dragleave(event: DragEvent & { currentTarget: HTMLElement }) {
		if (!(event.relatedTarget instanceof Node) || !event.currentTarget.contains(event.relatedTarget)) dropDirectory = undefined;
	}

	function drop(event: DragEvent) {
		if (!event.dataTransfer?.types.includes('Files')) return;
		event.preventDefault();
		dropDirectory = undefined;
		if (query) return;
		const files: File[] = [];
		const errors: string[] = [];
		for (const item of event.dataTransfer.items) {
			const file = item.getAsFile();
			if (!file) continue;
			if (item.webkitGetAsEntry()?.isDirectory) errors.push(`${file.name}: Directories cannot be uploaded`);
			else files.push(file);
		}
		uploadFiles(dropDestination(event), files, errors);
	}

	function copyEntry(entry: Entry) {
		copied = entry;
		pasteError = '';
	}

	async function paste(path: string) {
		if (!copied || pasting) return;
		pasting = true;
		pasteError = '';
		try {
			await copy(projectId, copied.path, path);
			if (path) expanded.add(path);
			reload();
		} catch (cause) {
			pasteError = cause instanceof Error ? cause.message : String(cause);
		} finally {
			pasting = false;
		}
	}

	function keydown(event: KeyboardEvent) {
		if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey) return;
		if (!(event.target instanceof HTMLElement) || !treeElement?.contains(event.target)) return;
		const entry = event.target === treeElement ? undefined : focused;
		if (event.key === 'F2' && entry && !event.ctrlKey && !event.metaKey) {
			event.preventDefault();
			renamer.start(entry.path, entry.dir);
		}
		if (event.ctrlKey === event.metaKey) return;
		const key = event.key.toLowerCase();
		if (key === 'c' && entry) {
			event.preventDefault();
			if (!event.repeat) copyEntry(entry);
		} else if (key === 'v' && copied) {
			event.preventDefault();
			if (!event.repeat) paste(entry?.dir ? entry.path : entry?.path.slice(0, Math.max(entry.path.lastIndexOf('/'), 0)) ?? '');
		}
	}

	function startCreate(path: string, dir: boolean) {
		if (creating) return;
		destination = { path, dir };
		name = '';
		createError = '';
		naming = true;
	}

	async function createEntry(event: SubmitEvent) {
		event.preventDefault();
		if (!name.trim() || creating) return;
		const path = destination.path ? `${destination.path}/${name.trim()}` : name.trim();
		creating = true;
		try {
			await create(projectId, path, destination.dir);
			if (destination.path) expanded.add(destination.path);
			reload();
			naming = false;
			if (!destination.dir) onopen(path);
		} catch (cause) {
			createError = cause instanceof RequestError && cause.status === 409
				? 'A file or directory with that name already exists.'
				: cause instanceof Error ? cause.message : String(cause);
		} finally {
			creating = false;
		}
	}

	function renamed(from: string, to: string) {
		const kept = { ...listings };
		for (const path of [...expanded]) {
			if (path === from || path.startsWith(`${from}/`)) {
				expanded.delete(path);
				expanded.add(to + path.slice(from.length));
				delete kept[path];
			}
		}
		listings = kept;
		reload();
		onrename(from, to);
	}

	async function deleteEntry() {
		if (!target || deleting) return;
		deleting = true;
		try {
			await remove(projectId, target.path);
			const kept = { ...listings };
			for (const path of expanded) {
				if (path === target.path || path.startsWith(`${target.path}/`)) {
					expanded.delete(path);
					delete kept[path];
				}
			}
			listings = kept;
			reload();
			confirming = false;
		} catch (cause) {
			error = cause instanceof Error ? cause.message : String(cause);
		} finally {
			deleting = false;
		}
	}
</script>

<svelte:window onkeydown={keydown} />

{#snippet actions(path: string, items: ReturnType<typeof entryItems>)}
	<Menu {items}>
		{#snippet trigger(props)}
			<IconButton {...props} label={`Actions for ${path}`}><DotsThree /></IconButton>
		{/snippet}
	</Menu>
{/snippet}

{#snippet byKind()}
	{#each groups as { kind, files } (kind)}
		{@const shown = !collapsed.has(kind)}
		<div class="row heading">
			<TreeRow name={kind} open={shown} muted onclick={() => collapsed.delete(kind) || collapsed.add(kind)}><span class="count">{files.length}</span></TreeRow>
		</div>
		{#if shown}
			<ul aria-label={kind}>
				{#each files as file (file.path)}
					{@const { name, dir } = split(file.path)}
					{@const entry = { name, path: file.path, dir: false, ignored: false }}
					{@const items = entryItems(entry, dir.slice(0, -1))}
					{@const change = kinds.get(file.path)}
					<li class="row" onfocusin={() => (focused = entry)}>
						<span class="main">
							<Menu context {items}>
								{#snippet trigger(props)}
									<TreeRow
										{...props}
										tabindex={0}
										{name}
										detail={dir}
										git={change}
										title={change ? `${file.path} (${change})` : file.path}
										onclick={(event) => {
											if (event.currentTarget.dataset.state !== 'open') onopen(file.path);
										}}
									/>
								{/snippet}
							</Menu>
							{#if file.chat}
								{@const chat = file.chat}
								<span class="chat">
									{#if openChats.has(chat.id)}
										<Chip slim variant="ghost" title={`Go to ${chat.title}`} onclick={() => onchat(chat.id)}><ChatCircle /><span class="title">{chat.title}</span></Chip>
									{:else}
										<Chip element="span" slim variant="ghost" title={`Last changed in ${chat.title}`}><ChatCircle /><span class="title">{chat.title}</span></Chip>
									{/if}
								</span>
							{/if}
						</span>
						<time datetime={new Date(file.modified).toISOString()} title={new Date(file.modified).toLocaleString()}>{age(file.modified, now)}</time>
						{@render actions(file.path, items)}
					</li>
				{/each}
			</ul>
		{/if}
	{/each}
{/snippet}

{#snippet tree(path: string, depth: number)}
	<ul>
		{#each listings[path] ?? [] as entry (entry.path)}
			{@const open = entry.dir && expanded.has(entry.path)}
			{@const kind = entry.dir ? undefined : kinds.get(entry.path)}
			{@const changed = kind ?? (entry.dir && marked.has(entry.path) ? 'modified' : undefined)}
			{@const items = entryItems(entry, path)}
			<li>
				<div class="row" class:dropTarget={entry.dir && dropDirectory === entry.path} data-upload-directory={entry.dir ? entry.path : path} onfocusin={() => (focused = entry)}>
					<Menu context {items}>
						{#snippet trigger(props)}
							<TreeRow
								{...props}
								tabindex={0}
								name={entry.name}
								{depth}
								open={entry.dir ? open : undefined}
								git={changed}
								letter={kind ? letters[kind] : changed ? '•' : undefined}
								muted={entry.ignored}
								title={kind ? `${entry.path} (${kind})` : entry.path}
								onclick={(event) => {
									if (event.currentTarget.dataset.state !== 'open') {
										if (entry.dir) toggle(entry.path);
										else onopen(entry.path);
									}
								}}
							/>
						{/snippet}
					</Menu>
					{@render actions(entry.path, items)}
				</div>
				{#if open}{@render tree(entry.path, depth + 1)}{/if}
			</li>
		{/each}
	</ul>
{/snippet}

<section aria-label="Files" {hidden} ondragover={dragover} ondragleave={dragleave} ondrop={drop}>
	<input type="file" multiple hidden bind:this={picker} onchange={picked} />
	<div class="arrangement">
		<Segmented aria-label="Arrangement" options={[{ value: 'folders', label: 'Folders' }, { value: 'kinds', label: 'Kinds' }]} bind:value={() => arrangement, onarrange} />
	</div>
	<Search bind:this={search} {projectId} {device} bind:query {includeIgnored} {uploading} onupload={() => chooseUpload('')} onignored={showIgnored} {onopen} />
	{#if !query}
		<Menu context items={creationItems('')}>
			{#snippet trigger(props)}
				{#if arrangement === 'kinds'}
					<div {...props} bind:this={treeElement} class="tree" class:dropTarget={dropDirectory === ''} role="group" aria-label="Files by kind" aria-busy={pasting || uploading}>{@render byKind()}</div>
				{:else}
					<div {...props} bind:this={treeElement} class="tree" class:dropTarget={dropDirectory === ''} role="group" aria-label="File tree" aria-busy={pasting || uploading}>{@render tree('', 0)}</div>
				{/if}
			{/snippet}
		</Menu>
		{#if arrangement === 'kinds' && recentsError}<p class="notice" role="alert">Could not read files</p>{/if}
		{#if pasteError}<p class="notice" role="alert">{pasteError}</p>{/if}
		{#if openError}<p class="notice" role="alert">{openError}</p>{/if}
		{#if uploadStatus}<p class="notice" role="status">{uploadStatus}</p>{/if}
		{#if uploadError}<p class="notice" role="alert">{uploadError}</p>{/if}
	{/if}
</section>

<Dialog
	bind:open={naming}
	title={destination.dir ? 'New Directory' : 'New File'}
	description={`Create in ${destination.path || 'Project root'}`}
>
	<form id="create-entry" onsubmit={createEntry}>
		<label for="entry-name">Name</label>
		<TextField id="entry-name" bind:value={name} required pattern="[^/]+" autocomplete="off" spellcheck="false" disabled={creating} />
		{#if createError}<p role="alert">{createError}</p>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={creating} onclick={() => (naming = false)}>Cancel</Button>
		<Button type="submit" form="create-entry" variant="primary" disabled={creating || !name.trim()}>{creating ? 'Creating…' : 'Create'}</Button>
	{/snippet}
</Dialog>

<Rename bind:this={renamer} {projectId} onrename={renamed} />

<Restore bind:this={restorer} {projectId} onrestore={reload} />

<Dialog
	bind:open={confirming}
	title={target?.dir ? 'Delete directory?' : 'Delete file?'}
	description={target ? `Permanently delete “${target.path}”${target.dir ? ' and all its contents' : ''}? This cannot be undone.` : ''}
>
	{#if error}<p role="alert">{error}</p>{/if}
	{#snippet actions()}
		<Button disabled={deleting} onclick={() => (confirming = false)}>Cancel</Button>
		<Button variant="danger" disabled={deleting} onclick={deleteEntry}>{deleting ? 'Deleting…' : 'Delete'}</Button>
	{/snippet}
</Dialog>

<style>
	section {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-height: 0;
	}

	section[hidden] {
		display: none;
	}

	.arrangement {
		margin: 0 var(--space-2) var(--space-2);
	}

	.tree {
		flex: 1;
		overflow: auto;
		padding: 0 var(--space-2) var(--space-3);
	}

	.heading {
		position: sticky;
		top: 0;
		z-index: 1;
		background: var(--chrome);
	}

	.count,
	time {
		flex: none;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
	}

	time {
		min-width: 3ch;
		padding: 0 var(--space-2) 0 var(--space-1);
		text-align: right;
	}

	.main {
		display: flex;
		flex: 1;
		align-self: stretch;
		align-items: center;
		min-width: 0;
	}

	/* Clips rather than overlapping the time once the name leaves no room at all. */
	.chat {
		display: flex;
		align-self: stretch;
		align-items: center;
		min-width: 0;
		overflow: hidden;
	}

	.title {
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.notice {
		margin: 0;
		padding: var(--space-1) var(--space-4);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	.notice[role='alert'] {
		color: var(--ansi-1);
	}

	.tree.dropTarget, .row.dropTarget {
		background: var(--selected-bg);
		box-shadow: inset 0 0 0 var(--border-width) var(--selected-border);
	}

	ul {
		margin: 0;
		padding: 0;
		list-style: none;
	}

	label {
		display: block;
		margin-bottom: var(--space-1);
	}

	.row {
		display: flex;
		align-items: center;
		border-radius: var(--radius-md);
	}

	.row:hover {
		background: var(--hover);
	}

	/* Shows row actions where a pointer can hover; touch keeps them visible. */
	@media (hover: none) {
		.row > :global(button:last-child:not(:first-child)) {
			opacity: 0.45;
		}
	}

	@media (hover: hover) {
		.row {
			position: relative;
		}

		.row > :global(button:last-child:not(:first-child)) {
			position: absolute;
			inset-block: 0;
			right: 0;
			min-height: 0;
			background: var(--chrome);
			opacity: 0;
			transition: opacity var(--dur-fast);
		}

		.row:hover > :global(button:last-child:not(:first-child)),
		.row:focus-within > :global(button:last-child:not(:first-child)),
		.row > :global(button[data-state='open']) {
			opacity: 1;
		}

		.row:hover > :global(button:last-child:not(:first-child)),
		.row > :global(button[data-state='open']) {
			background: var(--hover);
		}
	}
</style>
