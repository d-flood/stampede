<script lang="ts">
	import { clearSaved, download, list, remove, rename, reorder, type Artifact } from '#lib/artifacts.ts';
	import { age } from '#lib/chat/sessions.ts';
	import type { Chat, Device, SessionKey } from '#lib/device.svelte.ts';
	import { copy, RequestError } from '#lib/files.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Chip from '#lib/ui/Chip.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import TreeRow from '#lib/ui/TreeRow.svelte';
	import { sortable } from '#lib/ui/sortable.ts';
	import { onMount } from 'svelte';
	import AppWindow from '~icons/ph/app-window';
	import ChatCircle from '~icons/ph/chat-circle';
	import Copy from '~icons/ph/copy';
	import DotsSixVertical from '~icons/ph/dots-six-vertical';
	import DotsThree from '~icons/ph/dots-three';
	import DownloadSimple from '~icons/ph/download-simple';
	import Eraser from '~icons/ph/eraser';
	import PencilSimple from '~icons/ph/pencil-simple';
	import Trash from '~icons/ph/trash';

	type Props = {
		projectId: string;
		device: Device;
		/** Whether the section is on screen; it fetches nothing until it is. */
		visible: boolean;
		chats: Chat[];
		onopen(path: string): void;
		onchat(chatId: string): void;
		onresume(session: SessionKey): void;
		onrename(from: string, to: string): void;
		onremove(path: string): void;
	};

	let { projectId, device, visible, chats, onopen, onchat, onresume, onrename, onremove }: Props = $props();

	type Confirm = { title: string; description: string; label: string; run(): Promise<void> };

	let artifacts = $state.raw<Artifact[]>([]);
	let loaded = $state(false);
	let failed = $state(false);
	let now = $state(Date.now());
	let stale = true;
	let requests = 0;
	let confirming = $state<Confirm>();
	let confirmOpen = $state(false);
	let renaming = $state<Artifact>();
	let renameOpen = $state(false);
	let copying = $state<Artifact>();
	let copyOpen = $state(false);
	let value = $state('');
	let busy = $state(false);
	let error = $state('');
	let notice = $state('');

	onMount(() =>
		device.listen({
			message(message) {
				if (message.type === 'hello') refresh();
				else if (message.type === 'snapshots.changed' && message.projectId === projectId) refresh();
				else if (message.type === 'fs.changed' && message.projectId === projectId && message.paths.some((path) => /^artifacts(\/|$)/i.test(path))) refresh();
			}
		})
	);

	$effect(() => {
		if (!visible) return;
		if (stale) refresh();
		now = Date.now();
		const timer = setInterval(() => (now = Date.now()), 60_000);
		return () => clearInterval(timer);
	});

	async function refresh() {
		stale = true;
		if (!visible) return;
		stale = false;
		const request = ++requests;
		try {
			const listed = await list(projectId);
			if (request !== requests) return;
			artifacts = listed;
			failed = false;
			loaded = true;
			now = Date.now();
		} catch {
			if (request !== requests) return;
			stale = true;
			failed = true;
		}
	}

	/** The open Chat an artifact was last changed in, or one that has since resumed its Session. */
	function opened({ id, session }: NonNullable<Artifact['chat']>) {
		return chats.find((chat) => chat.id === id || (session && chat.agent === session.agent && chat.sessionStore === session.store && chat.agentSession === session.sessionId));
	}

	function reordered(order: string[]) {
		const named = new Map(artifacts.map((artifact) => [artifact.name, artifact]));
		artifacts = order.flatMap((name) => named.get(name) ?? []);
		requests++;
		reorder(projectId, order).catch(() => refresh());
	}

	function message(cause: unknown) {
		if (cause instanceof RequestError && cause.status === 409) return 'An artifact with that name already exists.';
		return cause instanceof Error ? cause.message : String(cause);
	}

	function items(artifact: Artifact) {
		return [
			{ label: 'Open', icon: AppWindow, onselect: () => onopen(artifact.path) },
			{ label: 'Download', icon: DownloadSimple, onselect: () => download(projectId, artifact.name) },
			{ label: 'Copy to a Project folder…', icon: Copy, onselect: () => start(artifact, 'copy') },
			...(artifact.saved
				? [{ label: 'Clear saved progress', icon: Eraser, onselect: () => ask({ title: 'Clear saved progress?', description: `“${artifact.title}” will forget what you did in it on this Host.`, label: 'Clear', run: () => clearSaved(projectId, artifact.name) }) }]
				: []),
			{ label: 'Rename', icon: PencilSimple, onselect: () => start(artifact, 'rename') },
			{
				label: 'Delete',
				icon: Trash,
				onselect: () =>
					ask({
						title: 'Delete artifact?',
						description: `Permanently delete “${artifact.title}” and its saved progress? This cannot be undone.`,
						label: 'Delete',
						run: async () => {
							await remove(projectId, artifact.name);
							onremove(artifact.path);
						}
					})
			}
		];
	}

	function ask(confirm: Confirm) {
		confirming = confirm;
		error = '';
		confirmOpen = true;
	}

	function start(artifact: Artifact, action: 'rename' | 'copy') {
		error = '';
		notice = '';
		if (action === 'rename') {
			renaming = artifact;
			value = artifact.name;
			renameOpen = true;
		} else {
			copying = artifact;
			value = '';
			copyOpen = true;
		}
	}

	async function run(action: () => Promise<void>) {
		if (busy) return;
		busy = true;
		error = '';
		try {
			await action();
			confirmOpen = renameOpen = copyOpen = false;
			refresh();
		} catch (cause) {
			error = message(cause);
		} finally {
			busy = false;
		}
	}

	function submitRename(event: SubmitEvent) {
		event.preventDefault();
		const artifact = renaming;
		const to = value.trim();
		if (!artifact || !to || to === artifact.name) return;
		run(async () => onrename(artifact.path, await rename(projectId, artifact.name, to)));
	}

	function submitCopy(event: SubmitEvent) {
		event.preventDefault();
		const artifact = copying;
		if (!artifact) return;
		run(async () => {
			const { path } = await copy(projectId, artifact.path, value.trim().replace(/^\/+|\/+$/g, ''));
			notice = `Copied to ${path}`;
		});
	}
</script>

<section aria-label="Artifacts">
	{#if failed}<p class="notice" role="alert">Could not read artifacts</p>{/if}
	{#if notice}<p class="notice" role="status">{notice}</p>{/if}
	{#if loaded && !artifacts.length}
		<div class="empty">
			<p class="title">No artifacts yet</p>
			<p>Quizzes, review tables, dashboards and mockups your Agents build show up here. Try asking a Chat to “make me a page that…”.</p>
		</div>
	{:else}
		<ol class="list" aria-label="Artifacts" {@attach sortable({ onreorder: reordered, handle: '.grip' })}>
			{#each artifacts as artifact (artifact.name)}
				{@const actions = items(artifact)}
				<li class="row" data-sort-id={artifact.name} data-sort-label={artifact.title} aria-label={artifact.title}>
					<IconButton class="grip" label={`Reorder ${artifact.title}`} title="Drag to reorder"><DotsSixVertical /></IconButton>
					<div class="text">
						<Menu context items={actions}>
							{#snippet trigger(props)}
								<TreeRow
									{...props}
									name={artifact.title}
									icon={AppWindow}
									title={`${artifact.title}\n${artifact.path}`}
									onclick={(event) => {
										if (event.currentTarget.dataset.state !== 'open') onopen(artifact.path);
									}}
								/>
							{/snippet}
						</Menu>
						<div class="meta">
							{#if artifact.chat}
								{@const chat = artifact.chat}
								{@const open = opened(chat)}
								{@const session = chat.session}
								{@const go = open ? () => onchat(open.id) : session ? () => onresume(session) : undefined}
								<Chip element={go ? 'button' : 'span'} slim variant="ghost" title={`${open ? 'Go to' : go ? 'Reopen' : 'Last changed in'} ${chat.title}`} onclick={go}><ChatCircle /><span class="label">{chat.title}</span></Chip>
							{/if}
							<time datetime={new Date(artifact.modified).toISOString()} title={new Date(artifact.modified).toLocaleString()}>{age(artifact.modified, now)}</time>
						</div>
					</div>
					<Menu items={actions}>
						{#snippet trigger(props)}
							<IconButton {...props} label={`Actions for ${artifact.title}`}><DotsThree /></IconButton>
						{/snippet}
					</Menu>
				</li>
			{/each}
		</ol>
	{/if}
</section>

<Dialog bind:open={confirmOpen} title={confirming?.title ?? ''} description={confirming?.description ?? ''}>
	{#if error}<p role="alert">{error}</p>{/if}
	{#snippet actions()}
		<Button disabled={busy} onclick={() => (confirmOpen = false)}>Cancel</Button>
		<Button variant="danger" disabled={busy} onclick={() => confirming && run(confirming.run)}>{confirming?.label}</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={renameOpen} title="Rename artifact" description={renaming ? `Rename the folder of “${renaming.title}”.` : ''}>
	<form id="rename-artifact" onsubmit={submitRename}>
		<label for="artifact-name">Name</label>
		<TextField id="artifact-name" bind:value required pattern="[^/\\]+" autocomplete="off" spellcheck="false" disabled={busy} />
		{#if error}<p role="alert">{error}</p>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={busy} onclick={() => (renameOpen = false)}>Cancel</Button>
		<Button type="submit" form="rename-artifact" variant="primary" disabled={busy || !value.trim() || value.trim() === renaming?.name}>{busy ? 'Renaming…' : 'Rename'}</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={copyOpen} title="Copy to a Project folder" description={copying ? `Copy “${copying.title}” into a folder, where it becomes ordinary files.` : ''}>
	<form id="copy-artifact" onsubmit={submitCopy}>
		<label for="artifact-folder">Folder</label>
		<TextField id="artifact-folder" bind:value placeholder="Project root" autocomplete="off" spellcheck="false" disabled={busy} />
		{#if error}<p role="alert">{error}</p>{/if}
	</form>
	{#snippet actions()}
		<Button disabled={busy} onclick={() => (copyOpen = false)}>Cancel</Button>
		<Button type="submit" form="copy-artifact" variant="primary" disabled={busy}>{busy ? 'Copying…' : 'Copy'}</Button>
	{/snippet}
</Dialog>

<style>
	section {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-height: 0;
	}

	/* Where a title starts past TreeRow's padding, icon and gap, so the line beneath lines up with it. */
	.list {
		--title: calc(var(--space-2) + var(--font-size-md) + var(--space-1));
		flex: 1;
		margin: 0;
		padding: 0 var(--space-2) var(--space-3);
		overflow: auto;
		list-style: none;
	}

	.row {
		position: relative;
		display: flex;
		align-items: center;
		border-radius: var(--radius-md);
		background: var(--chrome);
	}

	.row:hover {
		background: var(--hover);
	}

	.text {
		position: relative;
		display: flex;
		flex: 1;
		flex-direction: column;
		min-width: 0;
		padding-block: var(--space-1);
	}

	/* Stretches the title's button over both lines, so the whole row opens the artifact and only the Chat chip sits above it. */
	.text > :global(button)::after {
		content: '';
		position: absolute;
		inset: 0;
		border-radius: var(--radius-md);
	}

	.text > :global(button:focus-visible) {
		outline: none;
	}

	.text > :global(button:focus-visible)::after {
		outline: var(--focus-ring);
		outline-offset: var(--focus-inset);
	}

	.meta {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		min-width: 0;
		min-height: var(--control-min);
		padding: 0 var(--space-2) 0 var(--title);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	/* Pulls the ghost pill back by its padding so its icon lines up with the title. */
	.meta > :global(.chip) {
		position: relative;
		z-index: 1;
		flex: 0 1 auto;
		margin-left: calc(-1 * var(--space-2));
	}

	.label {
		overflow: hidden;
		text-overflow: ellipsis;
	}

	time {
		position: relative;
		flex: none;
		font-variant-numeric: tabular-nums;
	}

	.notice {
		margin: 0;
		padding: var(--space-1) var(--space-4);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		overflow-wrap: anywhere;
	}

	.notice[role='alert'] {
		color: var(--ansi-1);
	}

	.empty {
		margin: 0 var(--space-2);
		padding: var(--space-3);
		border: var(--border-width) dashed var(--border-strong);
		border-radius: var(--radius-md);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.empty p {
		margin: 0;
	}

	.empty .title {
		margin-bottom: var(--space-1);
		color: var(--color-fg);
		font-weight: 600;
	}

	label {
		display: block;
		margin-bottom: var(--space-1);
	}

	/* A mouse drags the whole row, so the grip only shows for the keyboard, in place of the icon. */
	@media (hover: hover) {
		.row > :global(.grip) {
			position: absolute;
			top: var(--space-1);
			left: 0;
			z-index: 1;
			width: var(--title);
			min-width: 0;
			height: var(--tree-row);
			min-height: 0;
			background: inherit;
			opacity: 0;
			pointer-events: none;
		}

		.row > :global(.grip:focus-visible) {
			opacity: 1;
		}

		.row > :global(button:last-child) {
			opacity: 0;
			transition: opacity var(--dur-fast);
		}

		.row:hover > :global(button:last-child),
		.row:focus-within > :global(button:last-child),
		.row > :global(button[data-state='open']) {
			opacity: 1;
		}
	}

	@media (hover: none) {
		.row > :global(.grip),
		.row > :global(button:last-child) {
			opacity: 0.45;
		}
	}

	/* The stretched button is already a full-size target, so the title line keeps only its text's height. */
	@media (pointer: coarse) {
		.text {
			padding-block: var(--space-2);
		}

		.text > :global(button) {
			min-height: 0;
		}
	}
</style>
