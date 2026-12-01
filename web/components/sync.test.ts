import { Sync } from '#lib/editor/sync.svelte.ts';
import { OpenFile } from '#lib/files.svelte.ts';
import { EditorView } from '@codemirror/view';
import { expect, test, vi } from 'vitest';

test('saving editor text preserves the first line ending on disk', async () => {
	const file = new OpenFile('project', 'file.txt');
	const save = vi.spyOn(file, 'save').mockResolvedValue({ hash: 'saved' });
	const content = 'a\r\nb\r\n';
	let view: EditorView;
	const sync = new Sync(() => file, () => view);
	view = new EditorView({ doc: content, extensions: [sync.listener] });
	try {
		sync.start({ content, hash: 'original' }, view.state.doc);
		file.dirty = true;
		await sync.write();
		expect(save).toHaveBeenLastCalledWith(content, 'original');
		view.dispatch({ changes: { from: 0, insert: 'c\n' } });
		await sync.write();
		expect(save).toHaveBeenLastCalledWith('c\r\na\r\nb\r\n', 'saved');

		for (const [mixed, normalized] of [['a\r\nb\nc', 'a\r\nb\r\nc'], ['a\nb\r\nc', 'a\nb\nc'], ['a', 'a']] as const) {
			sync.load({ content: mixed, hash: 'disk' });
			file.dirty = true;
			await sync.write();
			expect(save).toHaveBeenLastCalledWith(normalized, 'disk');
		}
		view.dispatch({ changes: { from: 1, insert: '\nb' } });
		await sync.write();
		expect(save).toHaveBeenLastCalledWith('a\nb', 'saved');
	} finally {
		view.destroy();
	}
});
