<script lang="ts">
	import { fileIcon } from '#lib/editor/file-icon.ts';
	import type { Kind } from '#lib/git.ts';
	import Folder from '~icons/ph/folder';
	import FolderOpen from '~icons/ph/folder-open';
	import Caret from '#lib/ui/Caret.svelte';
	import type { Component, Snippet } from 'svelte';
	import type { HTMLButtonAttributes } from 'svelte/elements';

	/** `detail` is secondary text that gives way before the name, and before anything beside the row. */
	type Props = HTMLButtonAttributes & { name: string; detail?: string; depth?: number; open?: boolean; git?: Kind; icon?: Component; letter?: string; muted?: boolean; faded?: boolean; children?: Snippet };

	let { name, detail, depth = 0, open, git, icon: Icon, letter, muted = false, faded = false, children, ...rest }: Props = $props();
</script>

<button
	type="button"
	class="entry"
	class:file={open === undefined}
	class:muted
	class:detailed={detail !== undefined}
	class:deleted={git === 'deleted'}
	style:--depth={depth}
	style:--git={git && `var(--git-${git})`}
	aria-expanded={open}
	{...rest}
>
	{#if open === undefined}<span class="icon" aria-hidden="true">{#if Icon}<Icon />{:else}<span class="file-icon">{@html fileIcon(name)}</span>{/if}</span>{:else}
		<Caret /><span class="icon" aria-hidden="true">{#if open}<FolderOpen />{:else}<Folder />{/if}</span>
	{/if}
	<span class="name" class:faded>{name}</span>
	{#if detail !== undefined}<span class="detail">{detail}</span>{/if}
	{@render children?.()}
	{#if letter}<span class="letter" aria-hidden="true">{letter}</span>{/if}
</button>

<style>
	.entry {
		display: flex;
		flex: 1;
		align-items: center;
		gap: var(--space-2);
		min-width: 0;
		min-height: var(--tree-row);
		padding: 0 var(--space-2) 0 calc(var(--space-2) + var(--depth) * var(--space-4));
		border: none;
		border-radius: inherit;
		background: none;
		color: var(--color-fg);
		font: inherit;
		text-align: start;
		cursor: pointer;
	}

	.entry:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-inset);
	}

	.icon {
		display: inline-flex;
		flex: none;
		justify-content: center;
		width: 1em;
		color: var(--muted-fg);
	}

	.file-icon {
		display: inline-flex;
		flex: none;
	}

	.file-icon > :global(svg) {
		width: 1em;
		height: 1em;
	}

	.muted {
		color: var(--muted-fg);
	}



	.name {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.file .name {
		color: var(--git, currentColor);
	}

	/* Takes its name's width, up to all of its container, before neighbours get any, so they give way first and the detail fills only what is left. */
	.detailed {
		flex: 1 0 auto;
		max-width: 100%;
	}

	.detailed .name {
		flex: 0 1 auto;
	}

	.detail {
		flex: 1 1 0;
		width: 0;
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.deleted .name {
		text-decoration: line-through;
	}

	.faded {
		opacity: 0.55;
	}

	.letter {
		flex: none;
		color: var(--git, var(--muted-fg));
		font-size: var(--font-size-sm);
		font-weight: 700;
	}
</style>
