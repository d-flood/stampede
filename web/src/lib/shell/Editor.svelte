<script module lang="ts">
	import { cached } from '#lib/paint.svelte.ts';

	const loadHtmlPreview = cached(() => import('#lib/shell/HtmlPreview.svelte'));
	const loadImagePreview = cached(() => import('#lib/shell/ImagePreview.svelte'));
	const loadMarkdownToolbar = cached(() => import('#lib/shell/MarkdownToolbar.svelte'));
	const loadMarkdownPreview = cached(() => import('#lib/shell/MarkdownPreview.svelte'));
</script>

<script lang="ts">
	import { edition, editor as settings } from '#lib/config.svelte.ts';
	import type { Device } from '#lib/device.svelte.ts';
	import { changeMarkers, setBaseline } from '#lib/editor/changes.ts';
	import { find } from '#lib/editor/find.ts';
	import { keybindings } from '#lib/editor/keymap.ts';
	import { language } from '#lib/editor/languages.ts';
	import { activeFormats, caretInTable, documentThemes, livePreview, smartQuotes, tableHelper, type DocumentTheme } from '#lib/markdown-editor';
	import { languageServer } from '#lib/editor/lsp-editor.ts';
	import type { LanguageServers } from '#lib/editor/lsp.svelte.ts';
	import { Sync } from '#lib/editor/sync.svelte.ts';
	import { theme } from '#lib/editor/theme.ts';
	import { indentedWrap } from '#lib/editor/wrap.ts';
	import { imageSource, OpenConfig, RequestError, type OpenFile } from '#lib/files.svelte.ts';
	import { projectHost } from '#lib/host-info.svelte.ts';
	import { supports } from '#lib/host-features.ts';
	import { hostOf, hostUrl, projectUrl } from '#lib/host.ts';
	import { documentName } from '#lib/paths.ts';
	import { form } from '#lib/form.ts';
	import { baseline, headOf, type Git } from '#lib/git.ts';
	import type { MarkdownMode } from '#lib/layout.ts';
	import { painted } from '#lib/paint.svelte.ts';
	import Conflict from '#lib/shell/Conflict.svelte';
	import ServerSwitch from '#lib/shell/ServerSwitch.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import SelectTrigger from '#lib/ui/SelectTrigger.svelte';
	import Toolbar from '#lib/ui/Toolbar.svelte';
	import { redoDepth, undoDepth } from '@codemirror/commands';
	import { setDiagnostics } from '@codemirror/lint';
	import { Compartment, EditorState, Prec, Text } from '@codemirror/state';
	import { EditorView, ViewPlugin, keymap, type ViewUpdate } from '@codemirror/view';
	import { basicSetup } from 'codemirror';
	import { flushSync, onMount, untrack } from 'svelte';
	import ArrowUDownLeft from '~icons/ph/arrow-u-down-left';
	import FileDoc from '~icons/ph/file-doc';
	import FloppyDisk from '~icons/ph/floppy-disk';
	import Printer from '~icons/ph/printer';
	import Warning from '~icons/ph/warning';

	type Props = {
		file: OpenFile;
		device: Device;
		servers: LanguageServers;
		git?: Git;
		active: boolean;
		displayed: boolean;
		focused: boolean;
		keepView?: boolean;
		markdownMode: MarkdownMode;
		documentTheme: DocumentTheme;
		onshowdiff(disk: string, buffer: string): void;
	};

	let { file, device, servers, git, active, displayed, focused, keepView = true, markdownMode = $bindable(), documentTheme = $bindable(), onshowdiff }: Props = $props();

	let container: HTMLDivElement;
	let view = $state.raw<EditorView>();
	let savedState: EditorState | undefined;
	let savedScroll = 0;
	let savedAnchor = 0;
	let hibernated = false;
	let loadGeneration = 0;
	let note = $state<string>();
	let narrow = $state(false);
	let wrapOverride = $state<boolean>();
	let spell = $state(false);
	const svg = $derived(/\.svg$/i.test(file.path) && !(file instanceof OpenConfig));
	const markdown = $derived(/\.(md|markdown)$/i.test(file.path) && !(file instanceof OpenConfig));
	const html = $derived(/\.html?$/i.test(file.path) && !(file instanceof OpenConfig));
	const previewable = $derived(svg || markdown || html);
	const prose = $derived(/\.(md|markdown|txt)$/i.test(file.path) && !(file instanceof OpenConfig));
	const wrapped = $derived(wrapOverride ?? (markdown || narrow));
	const wrapKind = $derived<'none' | 'plain' | 'indented'>(!wrapped ? 'none' : markdown ? 'plain' : 'indented');
	let appliedWrap: 'none' | 'plain' | 'indented' = 'none';
	const changeEntry = $derived(git?.isRepo ? git.changes.find((change) => change.path === file.path) : undefined);
	const original = $derived(git?.isRepo ? (changeEntry?.from ?? file.path) : undefined);
	const untracked = $derived(changeEntry?.kind === 'untracked' || changeEntry?.kind === 'added');
	const head = $derived(git && headOf(git, file.path));
	let renderedOverride = $state<boolean>();
	const rendered = $derived(renderedOverride ?? ((svg || (html && git?.isRepo === false)) && !file.cursor));
	let mode = $state<MarkdownMode>('source');
	let content = $state<string>();
	let inTable = $state(false);
	let formats = $state.raw<ReturnType<typeof activeFormats>>();
	let printing = $state(false);
	let exportDialog = $state(false);
	let exporting = $state(false);
	let installing = $state(false);
	let exportError = $state<string>();
	let exported = $state<string>();
	const formatted = $derived(markdown && !rendered && mode !== 'source');
	const pathLabel = $derived(markdown && edition() === 'work' ? documentName(file.path) : file.path);
	const themeName = $derived(documentThemes.find(({ id }) => id === documentTheme)!.name);
	const themeItems = $derived([{ heading: 'Document theme', items: documentThemes.map(({ id, name }) => ({ label: name, checked: id === documentTheme, onselect: () => (documentTheme = id) })) }]);
	const sync = new Sync(() => file, () => view, { get: () => savedState, set: (state) => (savedState = state) });
	const keys = new Compartment();
	const wrapping = new Compartment();
	const spelling = new Compartment();
	const syntax = new Compartment();
	const server = new Compartment();
	const writing = new Compartment();
	const lsp = $derived(supports(projectHost(file.projectId), 'language-servers'));
	let serverEnabled = false;
	let appliedKeymap: 'standard' | 'vim' = 'standard';
	let hasBaseline = false;
	let loaded: string;

	const wrapExtension = (kind: 'none' | 'plain' | 'indented') => (kind === 'plain' ? EditorView.lineWrapping : kind === 'indented' ? indentedWrap : []);

	const measureWidth = ViewPlugin.define((view) => {
		let last = 0;
		const check = () => {
			if (!last) return;
			const next = last < 100 * view.defaultCharacterWidth;
			if (next !== narrow) untrack(() => (narrow = next));
		};
		const observer = new ResizeObserver(([entry]) => {
			last = entry.contentRect.width;
			check();
		});
		observer.observe(view.dom);
		return {
			update(update: ViewUpdate) {
				if (update.geometryChanged) check();
			},
			destroy: () => observer.disconnect()
		};
	});

	function mountEditor(restoreScroll = false) {
		const gen = ++loadGeneration;
		loaded = file.path;
		Promise.all([file.read(), language(loaded)]).then(
			([contents, highlighting]) => {
				if (gen !== loadGeneration) return;
				file.deleted = false;
				if (contents.binary) {
					note = 'binary file';
					return;
				}
				if (previewable) content = contents.content;
				appliedWrap = wrapKind;
				serverEnabled = lsp;
				appliedKeymap = 'standard';
				const doc = Text.of(contents.content.split(/\r\n?|\n/));
				const anchor = Math.min(savedAnchor, doc.length);
				const initial = EditorState.create({
					doc,
					selection: restoreScroll && anchor > 0 ? { anchor } : undefined,
					extensions: [
						keys.of([]),
						wrapping.of(wrapExtension(appliedWrap)),
						measureWidth,
						spelling.of([]),
						keymap.of([{ key: 'Mod-s', run: () => (sync.write(), true) }]),
						basicSetup,
						find,
						changeMarkers,
						syntax.of(highlighting),
						theme,
						sync.listener,
						previewable ? EditorView.updateListener.of((update) => {
							if (update.docChanged) content = update.state.doc.toString();
						}) : [],
						server.of(languageServer(servers, file.projectId, loaded, true)),
						writing.of(writingExtension())
					]
				});
				if (active || keepView) {
					const created = new EditorView({ parent: container, state: initial });
					view = created;
					if (restoreScroll && savedScroll) {
						const top = savedScroll;
						requestAnimationFrame(() => { if (view === created) created.scrollDOM.scrollTop = top; });
					}
				} else if (file.dirty) {
					savedState = initial;
				} else {
					hibernated = true;
				}
				sync.start(contents, initial.doc);
			},
			(error: Error) => {
				if (gen !== loadGeneration) return;
				if (error instanceof RequestError && error.status === 404) file.deleted = true;
				note = error.message;
			}
		);
	}

	onMount(() => {
		if (markdown) {
			void loadMarkdownToolbar();
			if (rendered) void loadMarkdownPreview();
			show(file.cursor && markdownMode === 'preview' ? 'live' : markdownMode);
		} else if (html && rendered) {
			void loadHtmlPreview();
		} else if (svg && rendered) {
			void loadImagePreview();
		}
		mountEditor(false);
		const unlisten = sync.listen(device);
		return () => {
			loadGeneration++;
			unlisten();
			savedState = undefined;
			hibernated = false;
			view?.destroy();
		};
	});

	function writingExtension() {
		if (!markdown) return [];
		const tools = [
			mode === 'write' ? [] : tableHelper,
			// closeBrackets would otherwise pair a straight quote before it could curl.
			Prec.high(smartQuotes),
			EditorView.updateListener.of((update) => {
				if (mode === 'write') formats = activeFormats(update.state);
				else if (update.docChanged || update.selectionSet || update.transactions.some((tr) => tr.reconfigured)) inTable = caretInTable(update.state);
			})
		];
		return mode === 'live' || mode === 'write' ? [tools, livePreview({ write: mode === 'write', image: (src) => imageSource(file.projectId, file.path, src) })] : tools;
	}

	function show(next: MarkdownMode) {
		mode = next;
		renderedOverride = next === 'preview';
		if (next !== 'preview') view?.dispatch({ effects: writing.reconfigure(writingExtension()) });
	}

	function choose(next: MarkdownMode) {
		markdownMode = next;
		show(next);
	}

	function print() {
		flushSync(() => (printing = true));
		addEventListener('afterprint', () => (printing = false), { once: true });
		window.print();
	}

	async function exportWord() {
		exporting = true;
		exportError = undefined;
		exported = undefined;
		try {
			if (file.dirty) await sync.write();
			if (file.dirty) throw new Error('Save your changes before exporting.');
			const response = await fetch(projectUrl(file.projectId, 'export'), {
				method: 'POST',
				headers: { 'content-type': 'application/json' },
				body: JSON.stringify({ path: file.path, format: 'docx', theme: documentTheme })
			});
			if (!response.ok) throw new Error(await response.text());
			const result = await response.json();
			if (result.needs === 'converter') exportDialog = true;
			else {
				exportDialog = false;
				exported = result.path.split('/').at(-1);
			}
		} catch (error) {
			exportError = String(error instanceof Error ? error.message : error);
		} finally {
			exporting = false;
		}
	}

	async function installConverter() {
		installing = true;
		exportError = undefined;
		try {
			const response = await fetch(hostUrl(hostOf(file.projectId), '/api/converter/install'), { method: 'POST' });
			if (!response.ok) throw new Error(await response.text());
			const updates = (await response.text()).trim().split('\n');
			const result = JSON.parse(updates.at(-1)!);
			if (result.state !== 'installed') throw new Error(result.message ?? 'Could not install the converter.');
			exportDialog = false;
			await exportWord();
		} catch (error) {
			exportError = error instanceof Error ? error.message : String(error);
		} finally {
			installing = false;
		}
	}

	function toggleWrap() {
		if (!view) return;
		wrapOverride = !wrapped;
	}

	$effect(() => {
		const kind = wrapKind;
		untrack(() => {
			if (!view || kind === appliedWrap) return;
			appliedWrap = kind;
			view.dispatch({ effects: wrapping.reconfigure(wrapExtension(kind)) });
		});
	});

	function toggleSpell() {
		if (!view) return;
		spell = !spell;
		view.dispatch({ effects: spelling.reconfigure(spell ? EditorView.contentAttributes.of({ spellcheck: 'true' }) : []) });
	}

	$effect(() => {
		const current = view;
		const next = settings.keymap;
		if (!current || next === appliedKeymap) return;
		let stale = false;
		keybindings(next).then((extension) => {
			if (stale) return;
			current.dispatch({ effects: keys.reconfigure(extension) });
			appliedKeymap = next;
		});
		return () => {
			stale = true;
		};
	});

	$effect(() => {
		const [current, path, commit, added] = [view, original, head, untracked];
		if (!current || file instanceof OpenConfig) return;
		if (path === undefined) {
			if (hasBaseline) {
				hasBaseline = false;
				current.dispatch({ effects: setBaseline.of(null) });
			}
			return;
		}
		if (added || !commit) {
			hasBaseline = true;
			current.dispatch({ effects: setBaseline.of(current.state.toText('')) });
			return;
		}
		let stale = false;
		baseline(file.projectId, commit, path).then((content) => {
			if (!stale) {
				hasBaseline = true;
				current.dispatch({ effects: setBaseline.of(current.state.toText(content)) });
			}
		});
		return () => {
			stale = true;
		};
	});

	$effect(() => {
		const [current, path] = [view, file.path];
		if (!current || path === loaded) return;
		loaded = path;
		untrack(() => sync.refresh());
		language(path).then((extension) => {
			if (loaded === path) current.dispatch({ effects: [syntax.reconfigure(extension), server.reconfigure(languageServer(servers, file.projectId, path, true))] });
		});
	});

	$effect(() => {
		const [current, enabled] = [view, lsp];
		if (!current || enabled === serverEnabled) return;
		serverEnabled = enabled;
		current.dispatch({ effects: server.reconfigure(enabled ? languageServer(servers, file.projectId, loaded, true) : []) });
		if (enabled) servers.displayed(current, displayed && !rendered);
		else current.dispatch(setDiagnostics(current.state, []));
	});

	$effect(() => {
		const live = active || keepView;
		if (!live) {
			untrack(() => {
				if (!view) return;
				savedScroll = view.scrollDOM.scrollTop;
				savedAnchor = view.state.selection.main.head;
				if (file.dirty || undoDepth(view.state) > 0 || redoDepth(view.state) > 0) {
					savedState = view.state;
					hibernated = false;
				} else {
					savedState = undefined;
					hibernated = true;
				}
				servers.displayed(view, false);
				view.destroy();
				view = undefined;
			});
			return;
		}
		untrack(() => {
			if (view || !container) return;
			if (savedState) {
				if (previewable) content = savedState.doc.toString();
				const restored = new EditorView({ parent: container, state: savedState });
				savedState = undefined;
				view = restored;
				const top = savedScroll;
				if (top) requestAnimationFrame(() => { if (view === restored) restored.scrollDOM.scrollTop = top; });
			} else if (hibernated) {
				hibernated = false;
				mountEditor(true);
			}
		});
	});

	$effect(() => {
		const current = view;
		if (current) servers.displayed(current, displayed && !rendered);
	});

	$effect(() => {
		if (active && (note || (!rendered && view) || ((markdown || html) && rendered && content !== undefined))) painted(file.id);
	});

	$effect(() => {
		if (focused && !rendered && view && form() === 'desktop') view.focus();
	});

	$effect(() => {
		const cursor = file.cursor;
		if (!view || !cursor) return;
		if (markdown && mode === 'preview') show('live');
		else renderedOverride = false;
		const { doc } = view.state;
		const line = doc.line(Math.min(Math.max(cursor.line, 1), doc.lines));
		const anchor = Math.min(line.from + cursor.column - 1, line.to);
		view.dispatch({ selection: { anchor }, effects: EditorView.scrollIntoView(anchor, { y: 'center' }) });
		file.cursor = undefined;
	});
</script>

<div class="editor" role="tabpanel" hidden={!active}>
	<Toolbar projectId={file.projectId} title={file.path} prose={formatted} path={formatted && form() === 'desktop' ? undefined : pathLabel} deleted={file.deleted} wrap={previewable}>
		{#if svg}
			<Segmented aria-label="View" options={[{ value: true, label: 'Rendered' }, { value: false, label: 'Source' }]} bind:value={() => rendered, (next) => (renderedOverride = next)} />
		{:else if markdown}
			<Segmented aria-label="View" options={[{ value: 'write', label: 'Write' }, { value: 'live', label: 'Markdown' }, { value: 'source', label: 'Source' }, { value: 'preview', label: 'Preview' }]} bind:value={() => mode, choose} />
		{:else if html}
			<Segmented aria-label="View" options={[{ value: false, label: 'Edit' }, { value: true, label: 'Preview' }]} bind:value={() => rendered, (next) => (renderedOverride = next)} />
		{/if}
		{#if markdown && rendered}
			<span class="theme">
				<Menu items={themeItems} align="end">
					{#snippet trigger(props)}<SelectTrigger {...props} bare value={themeName} aria-label="Document theme: {themeName}" title="Document theme" />{/snippet}
				</Menu>
			</span>
			<span class="document-actions">
				<IconButton label="Print" title="Print or save as PDF" onclick={print}><Printer /></IconButton>
				<IconButton label="Export to Word" title="Export to Word" onclick={exportWord} disabled={exporting || installing || file.deleted || !view}><FileDoc /></IconButton>
				{#if view}<IconButton label="Save" title="Save" onclick={() => sync.write()} disabled={!file.dirty}><FloppyDisk /></IconButton>{/if}
			</span>
		{:else if markdown}
			<IconButton label="Export to Word" title="Export to Word" onclick={exportWord} disabled={exporting || installing || file.deleted || !view}><FileDoc /></IconButton>
		{/if}
		{#if !rendered && supports(projectHost(file.projectId), 'language-servers')}<ServerSwitch {servers} projectId={file.projectId} path={file.path} />{/if}
		{#if view && !rendered}
			<IconButton label="Line wrapping" title="Line wrapping" pressed={wrapped} onclick={toggleWrap}><ArrowUDownLeft /></IconButton>
			{#if prose}<IconButton label="Spell check" title="Spell check" pressed={spell} onclick={toggleSpell}><span class="squiggle">abc</span></IconButton>{/if}
		{/if}
		{#if (form() === 'phone' || rendered || mode === 'write') && view && !(markdown && rendered)}
			<IconButton label="Save" title="Save" onclick={() => sync.write()} disabled={!file.dirty}><FloppyDisk /></IconButton>
		{/if}
		{#if markdown && view && !rendered && form() === 'desktop'}
			{#await loadMarkdownToolbar() then { default: MarkdownToolbar }}
				<MarkdownToolbar {view} {inTable} write={mode === 'write'} {formats} />
			{/await}
		{/if}
	</Toolbar>
	{#if exported}<div class="export-notice" role="status">Exported {exported}</div>
	{:else if exporting && !exportDialog}<div class="export-notice" role="status">Exporting to Word…</div>
	{:else if exportError && !exportDialog}<div class="export-notice" role="alert">{exportError}</div>{/if}
	<Dialog bind:open={exportDialog} title="Install Word converter?" description="To export to Word, Stampede needs a one-time download of Pandoc (about 40 MB). It installs in Stampede’s own storage." dismissible={!installing}>
		{#if installing}<div role="status">Installing converter…</div>{/if}
		{#if exportError}<div class="install-error" role="alert">{exportError}</div>{/if}
		{#snippet actions()}
			<Button disabled={installing} onclick={() => (exportDialog = false)}>Cancel</Button>
			<Button variant="primary" busy={installing} disabled={installing} onclick={installConverter}>Install</Button>
		{/snippet}
	</Dialog>
	<Conflict {sync} onshowdiff={(disk) => view && onshowdiff(disk, view.state.doc.toString())} />
	{#if file instanceof OpenConfig && file.invalid}
		{@const { line, message } = file.invalid}
		<div class="invalid" role="alert">
			<span class="message"><Warning /> Not applied; the last good config stays in force.</span>
			<code>{line ? `Line ${line}: ` : ''}{message}</code>
		</div>
	{/if}
	<div class="content" hidden={rendered} bind:this={container}>
		{#if note}<p>{note}</p>{/if}
	</div>
	{#if markdown && view && !rendered && form() === 'phone'}
		{#await loadMarkdownToolbar() then { default: MarkdownToolbar }}
			<MarkdownToolbar {view} {inTable} write={mode === 'write'} {formats} docked />
		{/await}
	{/if}
	{#if rendered}
		<div class="content">
			{#if note}<p role="alert">{note}</p>
			{:else if content !== undefined}
				{#if markdown}
					{#await loadMarkdownPreview() then { default: MarkdownPreview }}
						<MarkdownPreview text={content} theme={documentTheme} {printing} image={(src) => imageSource(file.projectId, file.path, src)} />
					{/await}
				{:else if html}
					{#await loadHtmlPreview() then { default: HtmlPreview }}
						<HtmlPreview text={content} title={file.name} />
					{/await}
				{:else}
					{#await loadImagePreview() then { default: ImagePreview }}
						<ImagePreview {file} {device} {active} {content} />
					{/await}
				{/if}
			{/if}
		</div>
	{/if}
</div>

<style>
	.editor {
		display: flex;
		flex-direction: column;
		height: 100%;
	}

	.editor[hidden] {
		display: none;
	}





	.export-notice {
		padding: var(--space-2) var(--space-3);
		border-bottom: var(--border-width) solid var(--border);
		color: var(--muted-fg);
		overflow-wrap: anywhere;
	}

	[role='alert'].export-notice,
	.install-error {
		color: var(--ansi-1);
	}

	.document-actions {
		display: flex;
		gap: var(--space-2);
	}

	.theme {
		display: flex;
		min-width: 0;
	}

	.squiggle {
		text-decoration: underline wavy var(--ansi-1);
		text-underline-offset: 2px;
	}


	.invalid {
		display: flex;
		flex: none;
		flex-direction: column;
		gap: var(--space-1);
		padding: var(--space-2) var(--space-3);
		border-bottom: var(--border-width) solid var(--border);
		background: color-mix(in srgb, var(--status-waiting) 16%, var(--color-bg));
	}

	.message {
		display: inline-flex;
		align-items: center;
		gap: var(--space-2);
	}

	.message :global(svg) {
		flex: none;
		color: var(--status-waiting);
	}

	code {
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
		white-space: pre-wrap;
	}

	.content {
		flex: 1;
		min-height: 0;
	}

	.content[hidden] {
		display: none;
	}

	p {
		margin: var(--space-6);
		color: var(--muted-fg);
		text-align: center;
	}
</style>
