<script lang="ts">
	import { isDark } from '#lib/scheme.svelte.ts';

	let { data, title, onready, onerror }: { data: ArrayBuffer; title: string; onready(): void; onerror(message: string): void } = $props();
	const tokens = ['--color-fg', '--muted-fg', '--accent', '--border', '--surface-2', '--font-size-chat', '--space-2', '--space-3', '--space-4', '--border-width'];
	let body = $state<string>();
	const scheme = $derived(isDark() ? 'dark' : 'light');

	$effect(() => {
		const arrayBuffer = data;
		let disposed = false;
		import('mammoth')
			.then(({ default: mammoth }) => mammoth.convertToHtml({ arrayBuffer }))
			.then(({ value }) => {
				if (disposed) return;
				body = inert(value);
				onready();
			}, () => {
				if (!disposed) onerror('Unable to read this Word document.');
			});
		return () => {
			disposed = true;
		};
	});

	const srcdoc = $derived.by(() => {
		if (body === undefined) return;
		const style = getComputedStyle(document.documentElement);
		const values = `${tokens.map((name) => `${name}:${style.getPropertyValue(name)}`).join(';')};color-scheme:${scheme}`;
		return `<!doctype html>
<html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; form-action 'none'; base-uri 'none'">
<style>:root{${values};color:var(--color-fg);font:var(--font-size-chat)/1.6 system-ui,sans-serif}*{box-sizing:border-box}body{margin:0;padding:var(--space-4);overflow-wrap:anywhere}main{max-width:75ch;margin:0 auto}main>:first-child{margin-top:0}h1,h2,h3,h4,h5,h6{line-height:1.25}a{color:var(--accent)}img{max-width:100%;height:auto}table{display:block;width:fit-content;max-width:100%;overflow-x:auto;overflow-wrap:normal;border-collapse:collapse}th,td{padding:var(--space-2) var(--space-3);border:var(--border-width) solid var(--border);vertical-align:top}th{background:var(--surface-2);text-align:start}:is(th,td)>:first-child{margin-top:0}:is(th,td)>:last-child{margin-bottom:0}blockquote{margin-left:0;padding-left:var(--space-3);border-left:var(--border-width) solid var(--border);color:var(--muted-fg)}</style>
</head><body><main>${body}</main></body></html>`;
	});

	// A link would otherwise navigate the frame itself to the network; a sandbox without popups refuses new windows.
	function inert(html: string) {
		const parsed = new DOMParser().parseFromString(html, 'text/html');
		for (const link of parsed.querySelectorAll('a[href]')) {
			if (!link.getAttribute('href')?.startsWith('#')) link.setAttribute('target', '_blank');
		}
		return parsed.body.innerHTML;
	}
</script>

<div class="preview">
	{#if srcdoc}<iframe {title} {srcdoc} sandbox="" referrerpolicy="no-referrer" style:color-scheme={scheme}></iframe>{/if}
</div>

<style>
	.preview {
		height: 100%;
	}

	iframe {
		display: block;
		width: 100%;
		height: 100%;
		border: 0;
	}
</style>
