<script lang="ts">
	import { renderDocument } from '#lib/chat/markdown.ts';
	import type { DocumentTheme } from '#lib/markdown-editor/document-themes.ts';
	import '#lib/markdown-editor/document-themes.css';

	type Props = { text: string; theme: DocumentTheme; printing?: boolean; image(src: string): string | null };

	let { text, theme, printing = false, image }: Props = $props();
	const html = $derived(withImages(renderDocument(text)));

	function withImages(html: string) {
		if (!html.includes('<img')) return html;
		const template = document.createElement('template');
		template.innerHTML = html;
		for (const element of template.content.querySelectorAll('img')) {
			const src = image(element.getAttribute('src') ?? '');
			if (src) element.setAttribute('src', src);
		}
		return template.innerHTML;
	}
</script>

<div class="markdown-preview" role="region" aria-label="Markdown preview">
	<article data-document-theme={theme} data-printing={printing || undefined}>{@html html}</article>
</div>

<style>
	.markdown-preview {
		box-sizing: border-box;
		height: 100%;
		overflow: auto;
		padding: var(--space-4);
	}

	@page {
		margin: 2cm;
	}

	@media print {
		:global(body:has([data-document-theme]:not([hidden] *))) {
			background: none;
		}

		:global(body:has([data-document-theme]:not([hidden] *)) :not(:has([data-document-theme]:not([hidden] *)), [data-document-theme], [data-document-theme] *)) {
			display: none !important;
		}

		:global(body :has([data-document-theme]:not([hidden] *))) {
			display: contents !important;
		}

		:global(body:has([data-printing]) [data-document-theme]:not([data-printing])) {
			display: none !important;
		}
	}
</style>
