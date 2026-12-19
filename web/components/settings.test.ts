import Settings, { openSettings } from '#lib/shell/Settings.svelte';
import type { Device } from '#lib/device.svelte.ts';
import type { Update } from '#lib/git.ts';
import { hostInfo, rememberHost } from '#lib/host-info.svelte.ts';
import { expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { page } from 'vitest/browser';

test('only an MSIX Host offers separate provider and Stampede reporting links', async ({ onTestFinished }) => {
	const previous = hostInfo();
	onTestFinished(() => rememberHost(undefined, previous));
	const host = { os: 'windows', home: 'C:\\Users\\test', edition: 'work' } as const;
	rememberHost(undefined, host);
	render(Settings, { running: { version: '1.0.0', released: true, bundled: true } });
	openSettings('general');
	const settings = page.getByRole('dialog', { name: 'Settings' });
	await expect.element(settings.getByText('Stampede Work 1.0.0')).toBeVisible();
	const report = settings.getByRole('button', { name: 'Report content' });
	expect(report.elements()).toHaveLength(0);

	rememberHost(undefined, { ...host, msix: true });
	await report.click();
	const dialog = page.getByRole('dialog', { name: 'Report content' });
	await expect.element(dialog.getByRole('link', { name: /OpenAI/ })).toHaveAttribute('href', 'https://openai.com/form/report-content/');
	await expect.element(dialog.getByRole('link', { name: /Anthropic/ })).toHaveAttribute('href', 'https://claude.com/form/anthropic-content-reporting');
	await expect.element(dialog.getByRole('link', { name: /Stampede/ })).toHaveAttribute('href', 'https://davidaflood.com/contact');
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
