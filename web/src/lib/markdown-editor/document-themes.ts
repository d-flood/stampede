export const documentThemes = [
	{ id: 'plain', name: 'Plain' },
	{ id: 'report', name: 'Report' },
	{ id: 'book', name: 'Book' }
] as const;

export type DocumentTheme = (typeof documentThemes)[number]['id'];

export function isDocumentTheme(value: unknown): value is DocumentTheme {
	return documentThemes.some(({ id }) => id === value);
}
