<script lang="ts">
	import { shortcutFrame } from '#lib/shell/shortcuts.ts';
	import { form } from '#lib/form.ts';
	import { getHtmlPreview, sandboxed, type HtmlItem } from '#lib/chat/html.ts';
	import ScriptError from '#lib/chat/ScriptError.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ArrowsOut from '~icons/ph/arrows-out';
	import X from '~icons/ph/x';

	let { item, full = false, onclose, onerror }: { item: HtmlItem; full?: boolean; onclose?: () => void; onerror?: (message: string) => void } = $props();
	const preview = getHtmlPreview();
	let frame = $state<HTMLIFrameElement>();
	let height = $state(240);

	const srcdoc = $derived(sandboxed(item.html, `addEventListener('DOMContentLoaded', () => {
	const resize = () => parent.postMessage({type:'stampede-html-size',height:Math.ceil(document.body.getBoundingClientRect().height)}, '*');
	new ResizeObserver(resize).observe(document.body);
	resize();
});`));
	let width = $state(0);
	let applied: string | undefined;
	// Hold new HTML while hidden: a frame loaded without layout measures everything as zero.
	const loaded = $derived.by(() => (width ? (applied = srcdoc) : applied));
	// Remount edited phone frames instead of adding a joint history entry.
	const phone = form() === 'phone';

	let reported = false;
	function report(message: string) {
		if (!reported && onerror) {
			reported = true;
			onerror(message);
		}
	}

	function resize(event: MessageEvent) {
		if (event.source !== frame?.contentWindow || event.data?.type !== 'stampede-html-size') return;
		const value = event.data.height;
		if (typeof value === 'number' && Number.isFinite(value)) height = Math.max(80, Math.min(1200, value));
	}
</script>

<svelte:window onmessage={resize} />

<section class="html" class:full class:elided={item.elided} aria-label={item.title} bind:clientWidth={width}>
	<div class="heading">
		<div class="title">{item.title}</div>
		{#if item.elided}
			<span class="trimmed">Trimmed</span>
		{:else if full}
			<IconButton label="Close full screen" onclick={onclose}><X /></IconButton>
		{:else}
			<IconButton label="Full screen" onclick={() => preview(item, report)}><ArrowsOut /></IconButton>
		{/if}
	</div>
	{#if !item.elided}
		<ScriptError {frame} doc={loaded} onerror={report} />
		{#key phone ? loaded : undefined}
			<iframe {@attach shortcutFrame} bind:this={frame} title={item.title} srcdoc={loaded} sandbox="allow-scripts" referrerpolicy="no-referrer" style:height={full ? undefined : `${height}px`}></iframe>
		{/key}
	{/if}
</section>

<style>
	.html {
		min-width: 0;
		overflow: hidden;
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
	}

	.heading {
		display: flex;
		flex-shrink: 0;
		align-items: center;
		gap: var(--space-2);
		padding: var(--space-1) var(--space-2) var(--space-1) var(--space-4);
		background: var(--surface-2);
		font-size: 0.92em;
	}

	.title {
		flex: 1;
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.elided .heading {
		min-height: var(--target-min);
		padding-right: var(--space-4);
	}

	.trimmed {
		flex: none;
		color: var(--muted-fg);
	}

	iframe {
		display: block;
		width: 100%;
		border: 0;
		background: var(--surface-1);
	}

	.full {
		display: flex;
		flex-direction: column;
		height: 100%;
		border: 0;
		border-radius: 0;
	}

	.full .heading {
		padding-top: max(var(--space-1), env(safe-area-inset-top));
		padding-right: max(var(--space-2), env(safe-area-inset-right));
		padding-left: max(var(--space-4), env(safe-area-inset-left));
	}

	.full iframe {
		flex: 1;
		min-height: 0;
	}
</style>
