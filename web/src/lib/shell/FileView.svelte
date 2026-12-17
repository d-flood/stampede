<script module lang="ts">
	import { cached } from '#lib/paint.svelte.ts';

	export const loadEditor = cached(() => import('#lib/shell/Editor.svelte'));
	const loadChangesTab = cached(() => import('#lib/shell/ChangesTab.svelte'));
	const loadDiff = cached(() => import('#lib/shell/Diff.svelte'));
	const loadMediaView = cached(() => import('#lib/shell/MediaView.svelte'));
	const loadImageView = cached(() => import('#lib/shell/ImageView.svelte'));
	const loadDocumentView = cached(() => import('#lib/shell/DocumentView.svelte'));
</script>

<script lang="ts">
	import type { Device } from '#lib/device.svelte.ts';
	import type { LanguageServers } from '#lib/editor/lsp.svelte.ts';
	import { documentKind, image, mediaKind, OpenChanges, OpenDiff, type OpenFile } from '#lib/files.svelte.ts';
	import type { Git } from '#lib/git.ts';
	import type { MarkdownMode } from '#lib/layout.ts';
	import type { DocumentTheme } from '#lib/markdown-editor/document-themes.ts';
	import type { PrReview } from '#lib/pr-reviews.ts';

	type Props = {
		file: OpenFile;
		device: Device;
		git?: Git;
		reviews?: PrReview[];
		servers: LanguageServers;
		active: boolean;
		displayed: boolean;
		focused: boolean;
		keepView?: boolean;
		markdownMode: MarkdownMode;
		documentTheme: DocumentTheme;
		onshowdiff(disk: string, buffer: string): void;
		onopen(path: string): void;
	};

	let { file, device, git, reviews, servers, active, displayed, focused, keepView = true, markdownMode = $bindable(), documentTheme = $bindable(), onshowdiff, onopen }: Props = $props();
</script>

{#if file instanceof OpenChanges}
	{#await loadChangesTab() then { default: ChangesTab }}
		<ChangesTab tab={file} {git} {device} active={displayed} {onopen} />
	{/await}
{:else if file instanceof OpenDiff}
	{#await loadDiff() then { default: Diff }}
		<Diff diff={file} {git} {reviews} {device} {servers} {active} {displayed} {focused} {onshowdiff} />
	{/await}
{:else if mediaKind(file.path)}
	{#await loadMediaView() then { default: MediaView }}
		<MediaView {file} {device} {active} />
	{/await}
{:else if image(file.path) && !/\.svg$/i.test(file.path)}
	{#await loadImageView() then { default: ImageView }}
		<ImageView {file} {device} {active} />
	{/await}
{:else if documentKind(file.path)}
	{#await loadDocumentView() then { default: DocumentView }}
		<DocumentView {file} {device} {active} />
	{/await}
{:else}
	{#await loadEditor() then { default: Editor }}
		<Editor {file} {device} {servers} {git} {active} {displayed} {focused} {keepView} bind:markdownMode bind:documentTheme {onshowdiff} />
	{/await}
{/if}
