/*
 * Supply these custom properties on the editor or an ancestor:
 * Typography: --markdown-font-prose, --markdown-font-mono, --markdown-font-ui,
 * --markdown-font-size, --markdown-font-size-code, --markdown-font-size-small.
 * Colors: --markdown-foreground, --markdown-muted, --markdown-accent,
 * --markdown-surface, --markdown-surface-raised, --markdown-hover,
 * --markdown-border, --markdown-border-strong.
 * Geometry: --markdown-space-1, --markdown-space-2, --markdown-space-3,
 * --markdown-space-4, --markdown-radius-small, --markdown-radius-medium,
 * --markdown-radius-large, --markdown-border-width, --markdown-target-min,
 * --markdown-shadow.
 */
export { documentThemes, isDocumentTheme, type DocumentTheme } from './document-themes.ts';
export { livePreview, footnotes } from './live-preview.ts';
export { imageSource, type ImageSource } from './preview-widgets.ts';
export {
	activeFormats,
	cycleHeading,
	insertLink,
	insertPipe,
	toggleBold,
	toggleBullets,
	toggleCode,
	toggleItalic,
	toggleNumbers,
	toggleQuote,
	toggleTasks
} from './markup.ts';
export { addColumn, caretInTable, nextCell, previousCell, tableHelper } from './tables.ts';
export { smartQuotes } from './smart-quotes.ts';
