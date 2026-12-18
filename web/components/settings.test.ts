import Settings, { openSettings } from '#lib/shell/Settings.svelte';
import type { Device } from '#lib/device.svelte.ts';
import type { Update } from '#lib/git.ts';
import { checkDesktop, desktop, updateDesktop } from '#lib/work-update.svelte.ts';
import { expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { page } from 'vitest/browser';

test('Work discards a verified update if restarting becomes unsafe during download', async () => {
	let reason = '';
	desktop.tray = 'direct';
	const request = vi.spyOn(window, 'fetch').mockImplementation(async (_, init) => {
		const { action } = JSON.parse(String(init?.body));
		if (action === 'check') return Response.json({ version: '1.1.0', entries: [] });
		if (action === 'download') reason = 'Save your edits before restarting.';
		return Response.json(null);
	});
	try {
		await checkDesktop();
		await updateDesktop([], () => reason, async () => {});
		expect(request).toHaveBeenLastCalledWith('/api/work-update', expect.objectContaining({
			body: JSON.stringify({ action: 'finish', install: false })
		}));
		expect(desktop.error).toContain(reason);
	} finally {
		request.mockRestore();
		desktop.tray = null;
		desktop.error = '';
		desktop.offer = null;
	}
});

test('a Release lists what changed and names the Chats it interrupts before applying', async () => {
	const send = vi.fn();
	const update: Update = {
		kind: 'release',
		version: '0.3.1',
		entries: [{ version: '0.3.1', notes: ['Chats stream faster.'] }, { version: '0.3.0', notes: ['Update from Settings.'] }],
		endsTerminals: false,
		state: 'available',
		interrupts: [{ chatId: 'chat', owner: { project: 'project' }, title: 'Port the parser' }]
	};
	render(Settings, { update, device: { send } as unknown as Device });
	openSettings('general');
	const settings = page.getByRole('dialog', { name: 'Settings' });
	const entries = settings.getByRole('region', { name: "What's new" });
	await expect.element(entries.getByText('Chats stream faster.')).toBeVisible();
	await expect.element(entries.getByText('Update from Settings.')).toBeInTheDocument();

	await settings.getByRole('button', { name: 'Update', exact: true }).click();
	const confirm = page.getByRole('dialog', { name: 'Update Stampede?' });
	await expect.element(confirm.getByText('Port the parser')).toBeVisible();
	expect(send).not.toHaveBeenCalled();
	await confirm.getByRole('button', { name: 'Update', exact: true }).click();
	expect(send).toHaveBeenCalledWith({ type: 'update.apply', version: '0.3.1', endsTerminals: false, interrupts: ['chat'] });
});

test('a source build keeps the rebuild notice and offers no Update button', async () => {
	render(Settings, { update: { kind: 'source', behind: 2, subjects: ['Third', 'Second'], pulled: false, head: 'abc' } });
	openSettings('general');
	const settings = page.getByRole('dialog', { name: 'Settings' });
	await expect.element(settings.getByText('2 new commits on origin. Pull, then run ./rebuild.')).toBeVisible();
	expect(settings.getByRole('button', { name: 'Update', exact: true }).elements()).toHaveLength(0);
});
