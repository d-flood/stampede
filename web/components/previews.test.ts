import type { Device } from '#lib/device.svelte.ts';
import type { LanguageServers } from '#lib/editor/lsp.svelte.ts';
import { OpenFile } from '#lib/files.svelte.ts';
import FileView from '#lib/shell/FileView.svelte';
import { expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';

test('PDF, Word, Excel and CSV files open their previews rather than the editor', async () => {
	const device = { listen: () => () => {} } as unknown as Device;
	const original = globalThis.fetch;
	vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) =>
		input === '/api/projects/project/document?path=figures.csv' ? new Response('City,Count\n"Cambridge, MA",3\n') : original(input, init)
	);
	for (const [path, preview] of [['report.pdf', 'PDF preview'], ['draft.DOCX', 'Word preview'], ['budget.xlsx', 'Sheet preview'], ['figures.csv', 'Sheet preview']]) {
		const view = await render(FileView, {
			file: new OpenFile('project', path),
			device,
			servers: {} as LanguageServers,
			active: true,
			displayed: true,
			focused: true,
			markdownMode: 'live',
			documentTheme: 'plain',
			onshowdiff() {},
			onopen() {}
		});
		await expect.element(view.getByRole('tabpanel', { name: preview })).toBeVisible();
		expect(view.getByRole('tabpanel').elements()).toHaveLength(1);
		if (path === 'figures.csv') await expect.element(view.getByRole('cell', { name: 'Cambridge, MA' })).toBeVisible();
		await view.unmount();
	}
});
