<script lang="ts">
	import { edition } from '#lib/config.svelte.ts';
	import { adopt, artifactOf } from '#lib/artifacts.ts';
	import type { Chat, Device } from '#lib/device.svelte.ts';
	import { copy, download, list, openWithDefaultApp, recent, remove, upload, RequestError, type Cursor, type Entry } from '#lib/files.svelte.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import { letters, split, type Change } from '#lib/git.ts';
	import { fileVisibility, selectIgnoredFiles } from '#lib/sidebar.svelte.ts';
	import { loadEditor } from '#lib/shell/FileView.svelte';
	import Rename from '#lib/shell/Rename.svelte';
	import Restore from '#lib/shell/Restore.svelte';
	import Search from '#lib/shell/Search.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import NewEntry from '#lib/shell/NewEntry.svelte';
	import FileText from '~icons/ph/file-text';
	import { documentLabels } from '#lib/paths.ts';
	import TreeRow from '#lib/ui/TreeRow.svelte';
	import { onMount } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import ArrowLineUp from '~icons/ph/arrow-line-up';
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
		activePath?: string;
		/** Whether the Project is a plain folder, whose pages can become artifacts. */
		plain: boolean;
		/** The Project's open Chats, whose titles a file changed in one leads to. */
		chats: Chat[];
		onchat(chatId: string): void;
		onopen(path: string, cursor?: Cursor, write?: boolean): void;
		onrename(from: string, to: string): void;
		onartifact(path: string): void;
	};

	let { projectId, device, changes, hidden, activePath, plain, chats, onchat, onopen, onrename, onartifact }: Props = $props();

	let query = $state('');
	const includeIgnored = $derived(fileVisibility.includeIgnored);
	let listings = $state.raw<Record<string, Entry[]>>({});
	let limits = $state.raw<Record<string, number>>({});
	const INITIAL_DIR_ROWS = 36;
	const DIR_BATCH = 120;
	let editorWarmed = false;
	function warmEditor() {
		if (editorWarmed) return;
		editorWarmed = true;
		void loadEditor();
	}
	let target = $state<Entry>();
	let confirming = $state(false);
	let deleting = $state(false);
	let error = $state('');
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
	let creator: NewEntry;
	let renamer: Rename;
	let restorer: Restore;
	let search: Search;
	let treeElement = $state<HTMLDivElement>();
	let focused: Entry | undefined;
	let context = $state.raw<Entry>();
	let menuEntry = $state.raw<Entry>();
	let menuOpen = $state(false);
	const expanded = new SvelteSet<string>();

	function openRowMenu(entry: Entry) {
		menuEntry = entry;
		menuOpen = true;
	}
	const kinds = $derived(new Map(changes.map((change) => [change.path, change.kind])));
	const marked = $derived(new Set(changes.flatMap(({ path, from }) => [...parents(path), ...parents(from ?? '')])));
	let changers = $state.raw<Map<string, string>>();
	let reading: Promise<void> | undefined;

	onMount(() => {
		load('');
		return device.listen({
			message(message) {
				if (message.type === 'hello') {
					changers = undefined;
					return reload();
				}
				if (message.type === 'snapshots.changed' && message.projectId === projectId) changers = undefined;
				if (message.type !== 'fs.changed' || message.projectId !== projectId) return;
				changers = undefined;
				if (message.overflow) return reload();
				// Refresh the parent listing when its folder gains or loses an index page.
				const dirs = new Set(message.paths.flatMap((path) => (path === 'index.html' || path.endsWith('/index.html') ? [parent(path), parent(parent(path))] : [parent(path)])));
				for (const dir of dirs) if (dir === '' || expanded.has(dir)) load(dir);
			}
		});
	});

	/** Learns which Chat last changed each file, for the menu that offers to go to it. */
	function readChangers() {
		if (changers || reading) return;
		reading = recent(projectId).then(
			(files) => {
				changers = new Map(files.flatMap((file) => (file.chat ? [[file.path, file.chat.id]] : [])));
			},
			() => {}
		).finally(() => (reading = undefined));
	}

	function parents(path: string) {
		const parts = path.split('/');
		return parts.slice(1).map((_, index) => parts.slice(0, index + 1).join('/'));
	}

	async function load(path: string) {
		const ignored = includeIgnored;
		const entries = await list(projectId, path, ignored).catch((error) => {
			if (error instanceof RequestError && error.status === 404) return [];
			throw error;
		});
		if (ignored !== includeIgnored || (path && !expanded.has(path))) return;
		const first = !Object.hasOwn(listings, path);
		listings = { ...listings, [path]: entries };
		if (first && entries.length > INITIAL_DIR_ROWS) {
			limits = { ...limits, [path]: INITIAL_DIR_ROWS };
			const grow = () => {
				const current = listings[path];
				const next = (limits[path] ?? INITIAL_DIR_ROWS) + DIR_BATCH;
				if (!current || (path && !expanded.has(path)) || next >= current.length) {
					const rest = { ...limits };
					delete rest[path];
					limits = rest;
				} else {
					limits = { ...limits, [path]: next };
					requestAnimationFrame(grow);
				}
			};
			requestAnimationFrame(grow);
		}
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
		selectIgnoredFiles(!includeIgnored);
		reload();
	}

	function confirm(entry: Entry) {
		if (deleting) return;
		target = entry;
		error = '';
		confirming = true;
	}

	function contextTarget(event: MouseEvent) {
		const path = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-entry]')?.dataset.entry : undefined;
		context = path ? listings[parent(path)]?.find((entry) => entry.path === path) : undefined;
	}

	function parent(path: string) {
		return path.slice(0, Math.max(path.lastIndexOf('/'), 0));
	}

	function entryItems(entry: Entry) {
		const chat = chats.find(({ id }) => id === changers?.get(entry.path));
		const page = entry.hasIndex || (!entry.dir && /\.html?$/i.test(entry.name));
		return [
			...(plain && page && !artifactOf(entry.path) ? [{ label: 'Move to Artifacts', icon: ArrowLineUp, onselect: () => moveToArtifacts(entry.path) }] : []),
			...(chat ? [{ label: `Go to ${chat.title}`, icon: ChatCircle, onselect: () => onchat(chat.id) }] : []),
			...(!entry.dir && projectHost(projectId).local ? [{ label: 'Open with default app', icon: ArrowSquareOut, onselect: () => openOutside(entry.path) }] : []),
			{ label: 'Copy', icon: Copy, onselect: () => copyEntry(entry) },
			...(!entry.dir ? [{ label: 'Download', icon: DownloadSimple, onselect: () => download(projectId, entry.path) }] : []),
			...creationItems(entry.dir ? entry.path : parent(entry.path)),
			...(!entry.dir ? [{ label: 'Restore…', icon: ClockCounterClockwise, onselect: () => restorer.start(entry.path) }] : []),
			{ label: 'Rename', icon: PencilSimple, onselect: () => renamer.start(entry.path, entry.dir) },
			{ label: 'Delete', icon: Trash, onselect: () => confirm(entry) }
		];
	}

	function creationItems(path: string) {
		return [
			{ label: 'New document', icon: FileText, onselect: () => creator.start(projectId, path, 'document') },
			{ label: 'New File', icon: FilePlus, onselect: () => creator.start(projectId, path, 'file') },
			{ label: 'New Directory', icon: FolderPlus, onselect: () => creator.start(projectId, path, 'directory') },
			{ label: 'Upload Files…', icon: UploadSimple, disabled: uploading, onselect: () => chooseUpload(path) },
			{ label: 'Paste', icon: Clipboard, disabled: !copied || pasting, onselect: () => paste(path) }
		];
	}

	async function moveToArtifacts(path: string) {
		openError = '';
		try {
			const moved = await adopt(projectId, path);
			reload();
			onartifact(moved);
		} catch (cause) {
			openError = cause instanceof Error ? cause.message : String(cause);
		}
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

{#snippet tree(path: string, depth: number)}
	{@const all = listings[path] ?? []}
	{@const limit = limits[path]}
	{@const entries = limit !== undefined && all.length > limit ? all.slice(0, limit) : all}
	{@const label = edition() === 'work' ? documentLabels(all) : undefined}
	<ul>
		{#each entries as entry (entry.path)}
			{@const open = entry.dir && expanded.has(entry.path)}
			{@const kind = entry.dir ? undefined : kinds.get(entry.path)}
			{@const changed = kind ?? (entry.dir && marked.has(entry.path) ? 'modified' : undefined)}
			<li class:leaf={!open}>
				<div class="row" class:current={entry.path === activePath} data-entry={entry.path} class:dropTarget={entry.dir && dropDirectory === entry.path} data-upload-directory={entry.dir ? entry.path : path} onfocusin={() => (focused = entry)}>
					<TreeRow
						tabindex={0}
						aria-current={entry.path === activePath ? 'true' : undefined}
						name={entry.dir || !label ? entry.name : label(entry.name)}
						{depth}
						open={entry.dir ? open : undefined}
						git={changed}
						letter={kind ? letters[kind] : changed ? '•' : undefined}
						muted={entry.ignored}
						title={kind ? `${entry.path} (${kind})` : entry.path}
						onclick={() => {
							if (treeElement?.dataset.state !== 'open') {
								if (entry.dir) toggle(entry.path);
								else onopen(entry.path);
							}
						}}
					/>
					{#if menuEntry?.path === entry.path}
						<Menu items={entryItems(entry)} bind:open={menuOpen} onopen={readChangers}>
							{#snippet trigger(props)}
								<IconButton {...props} label={`Actions for ${entry.path}`}><DotsThree /></IconButton>
							{/snippet}
						</Menu>
					{:else}
						<IconButton
							label={`Actions for ${entry.path}`}
							aria-haspopup="menu"
							aria-expanded={false}
							onclick={() => openRowMenu(entry)}
							onkeydown={(event: KeyboardEvent) => event.key === 'ArrowDown' && (event.preventDefault(), openRowMenu(entry))}
						><DotsThree /></IconButton>
					{/if}
				</div>
				{#if open}{@render tree(entry.path, depth + 1)}{/if}
			</li>
		{/each}
	</ul>
{/snippet}

<section aria-label="Files" {hidden} ondragover={dragover} ondragleave={dragleave} ondrop={drop}>
	<input type="file" multiple hidden bind:this={picker} onchange={picked} />
	<Search bind:this={search} {projectId} {device} bind:query {includeIgnored} {uploading} ondocument={() => creator.start(projectId, '', 'document')} onupload={() => chooseUpload('')} onignored={showIgnored} {onopen} />
	{#if !query}
		<Menu context items={context ? entryItems(context) : creationItems('')} onopen={() => context && readChangers()}>
			{#snippet trigger(props)}
				<div
					{...props}
					bind:this={treeElement}
					onpointerenter={warmEditor}
					oncontextmenucapture={contextTarget}
					onpointerdowncapture={(event) => event.pointerType !== 'mouse' && contextTarget(event)}
					class="tree"
					class:dropTarget={dropDirectory === ''}
					role="group"
					aria-label="File tree"
					aria-busy={pasting || uploading}
				>
					{@render tree('', 0)}
				</div>
			{/snippet}
		</Menu>
		{#if pasteError}<p class="notice" role="alert">{pasteError}</p>{/if}
		{#if openError}<p class="notice" role="alert">{openError}</p>{/if}
		{#if uploadStatus}<p class="notice" role="status">{uploadStatus}</p>{/if}
		{#if uploadError}<p class="notice" role="alert">{uploadError}</p>{/if}
	{/if}
</section>

<NewEntry bind:this={creator} oncreate={(_, parent, path, kind) => {
	if (parent) expanded.add(parent);
	reload();
	if (kind !== 'directory') onopen(path, undefined, kind === 'document');
}} />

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
		<Button variant="primary" tone="danger" disabled={deleting} onclick={deleteEntry}>{deleting ? 'Deleting…' : 'Delete'}</Button>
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

	.tree {
		--tree-row: var(--file-row);
		flex: 1;
		overflow: auto;
		padding: 0 var(--space-2) var(--space-3);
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

	li.leaf {
		content-visibility: auto;
		contain-intrinsic-size: auto var(--tree-row);
	}

	.row {
		content-visibility: auto;
		contain-intrinsic-block-size: auto var(--tree-row);
		display: flex;
		align-items: center;
		border-radius: var(--radius-md);
	}

	.row:hover {
		background: var(--hover);
	}

	.row.current {
		background: var(--selected-bg);
		font-weight: 500;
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
