import { fileKind } from '#lib/files.svelte.ts';
import { expect, test } from 'vitest';

test('each kind of file takes its own extensions and leaves the rest to Other', () => {
	expect(['notes/Report.DOCX', 'budget.xls', 'site/index.htm', 'photo.jpeg', 'call.m4a', 'archive.zip'].map(fileKind)).toEqual(['Documents', 'Sheets', 'Pages', 'Images', 'Media', 'Other']);
});
