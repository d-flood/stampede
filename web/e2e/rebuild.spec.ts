import { expect, test } from './fixtures.ts';
import { writeFileSync } from 'node:fs';
import { openProject, openSettings, showSidebar } from './shell.ts';

test('a new server build offers a reload without discarding dirty edits', async ({ page }) => {
	let updated = false;
	let restart: (() => void) | undefined;
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		restart = () => { updated = true; socket.close(); server.close(); };
		server.onMessage((data) => {
			if (typeof data !== 'string') { socket.send(data); return; }
			const message = JSON.parse(data);
			if (message.type === 'hello' && updated) {
				message.buildId = 'next-build';
			}
			socket.send(JSON.stringify(message));
		});
	});
	const project = test.info().project.name === 'desktop' ? 'alpha' : 'beta';
	writeFileSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${project}/rebuild.txt`, 'before rebuild\n');
	await openProject(page, project);
	const update = page.getByRole('status').filter({ has: page.getByRole('button', { name: 'Reload', exact: true }) });
	await expect(update).toBeHidden();
	restart!();
	await expect(update).toBeVisible();
	await expect.poll(() => update.evaluate((element) => {
		const box = element.getBoundingClientRect();
		return box.left >= 0 && box.right <= window.innerWidth && box.top >= 0;
	})).toBe(true);
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'rebuild.txt', exact: true }).click();
	const editor = page.locator('.editor:not([hidden]) .cm-content');
	await editor.click();
	await page.keyboard.press('End');
	await page.keyboard.type(' with edits');
	await expect(update.getByRole('button', { name: 'Reload', exact: true })).toBeDisabled();
	await expect(editor).toContainText('with edits');
	await page.keyboard.press('ControlOrMeta+s');
	await expect(update.getByRole('button', { name: 'Reload', exact: true })).toBeEnabled();
	const settings = await openSettings(page, 'General');
	updated = false;
	await settings.getByRole('button', { name: 'Reload', exact: true }).click();
	await expect(settings).toBeHidden();
	await expect(page.getByRole('status').filter({ hasText: 'Stampede updated.' })).toBeHidden();
	await expect(editor).toContainText('with edits');
});

test('a failed frontend load retries once and can recover on return', { tag: '@desktop' }, async ({ page }) => {
	await page.clock.install();
	let loads = 0;
	let persistent = false;
	await page.route('/', async (route) => {
		loads++;
		await route.continue();
	});
	await page.route('**/api/edition', async (route) => {
		if (loads === 1 || persistent) await route.fulfill({ status: 500 });
		else await route.continue();
	});
	await page.goto('/', { waitUntil: 'domcontentloaded' });
	await expect(page.getByRole('navigation', { name: 'Projects' })).toBeVisible();
	expect(loads).toBe(2);
	await page.clock.fastForward(15_000);

	persistent = true;
	await page.reload({ waitUntil: 'domcontentloaded' });
	await expect.poll(() => loads).toBe(4);
	await expect(page.getByRole('button', { name: 'Reload' })).toBeVisible();
	await expect(page.waitForEvent('framenavigated', { timeout: 500 })).rejects.toThrow('Timeout');
	expect(loads).toBe(4);
	persistent = false;
	await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
	await expect(page.getByRole('navigation', { name: 'Projects' })).toBeVisible();
	expect(loads).toBe(5);
});
