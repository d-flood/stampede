import { expect, test } from './fixtures.ts';
import { closeSheet, newTab, openProject, openSettings, screen, showProjects } from './shell.ts';

test('Terminal dimensions follow project rail and sidebar toggles', { tag: '@desktop' }, async ({ page }) => {
	let resized: { cols: number; rows: number } | undefined;
	page.on('websocket', (socket) => socket.on('framereceived', ({ payload }) => {
		if (typeof payload !== 'string') return;
		const message = JSON.parse(payload);
		if (message.type === 'terminal.resized') resized = { cols: message.cols, rows: message.rows };
	}));
	await openProject(page, 'alpha');
	await newTab(page, 'Terminal');
	await expect.poll(() => screen(page), { timeout: 15_000 }).toMatch(/\S/);
	const terminal = page.getByRole('tabpanel').locator('.terminal').filter({ visible: true });
	await expect(terminal).not.toHaveClass(/resizing/);
	for (const name of ['Expand project rail', 'Collapse project rail', 'Sidebar', 'Sidebar']) {
		const before = await page.evaluate(() => window.terminal!.cols);
		await page.getByRole('button', { name, exact: true }).click();
		await expect.poll(() => page.evaluate(() => window.terminal!.cols)).not.toBe(before);
		await expect(terminal).not.toHaveClass(/resizing/);
		await expect.poll(async () => {
			const size = await page.evaluate(() => ({ cols: window.terminal!.cols, rows: window.terminal!.rows }));
			return size.cols > 0 && size.rows > 0 && size.cols === resized?.cols && size.rows === resized?.rows;
		}).toBe(true);
	}
});

test('rail-only placement survives reload and the collapsed Project opens worktree Tabs', { tag: '@desktop' }, async ({ page }) => {
	await openProject(page, 'alpha');
	const rail = page.getByRole('navigation', { name: 'Projects' });
	const alpha = rail.getByRole('button', { name: 'alpha', exact: true });
	await alpha.click({ button: 'right' });
	await page.getByRole('menuitem', { name: 'New worktree…' }).click();
	const dialog = page.getByRole('dialog', { name: 'New worktree' });
	await dialog.getByRole('textbox', { name: 'New branch' }).fill('topic');
	await dialog.getByRole('button', { name: 'Create' }).click();
	await expect(dialog).toBeHidden();
	await newTab(page, 'Fake Claude');
	const composer = page.getByRole('textbox', { name: 'Composer', exact: true });
	await expect(composer).toBeVisible();
	await alpha.click();
	await newTab(page, 'Terminal');
	await expect(page.locator('main .view .terminal:visible')).toBeVisible();
	const settings = await openSettings(page, 'Appearance');
	for (const name of ['Chat tabs', 'Other tabs']) {
		await settings.getByRole('radiogroup', { name }).getByRole('radio', { name: 'Project rail' }).click();
	}
	await settings.getByRole('button', { name: 'Close', exact: true }).click();
	await rail.getByRole('button', { name: 'Expand project rail' }).click();
	const saved = page.waitForResponse((response) => {
		const request = response.request();
		if (request.method() !== 'PUT' || !response.ok() || !request.url().endsWith('/layout')) return false;
		const layout = request.postDataJSON();
		return layout.rail?.open && layout.rail.folded.includes(layout.focusedProject);
	});
	await rail.getByRole('button', { name: 'Collapse alpha' }).click();
	await saved;
	await page.reload();
	await expect(rail.getByRole('button', { name: 'Expand alpha' })).toBeVisible();
	await expect(page.locator('main .strip')).toHaveCount(0);
	await expect.poll(() => page.locator('main .tabs > .view:visible').evaluate((node) => node.clientHeight)).toBe(await page.locator('main').evaluate((node) => node.clientHeight));
	await rail.getByRole('button', { name: 'Collapse project rail' }).click();
	const list = page.getByRole('dialog', { name: 'Tabs in alpha' });
	await alpha.press('Enter');
	await expect(list).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(alpha).toBeFocused();
	await alpha.click();
	await list.getByRole('button', { name: /Fake Claude/ }).click();
	await expect(list).toBeHidden();
	await expect(composer).toBeVisible();
	await rail.getByRole('button', { name: 'History' }).click();
	await expect(page.getByRole('dialog', { name: 'History' })).toBeVisible();
	await page.keyboard.press('Escape');
	await newTab(page, 'Terminal');
	await expect(page.locator('main .view .terminal:visible')).toBeVisible();
	await page.keyboard.press('Control+;');
	await page.keyboard.press('1');
	await expect(composer).toBeVisible();
	await expect(rail.getByRole('button', { name: 'Expand project rail' })).toBeVisible();
	await expect(page.locator('main .strip')).toHaveCount(0);
});

test('rail-only placement on a phone moves Tabs and their actions into the Projects sheet', { tag: '@phone' }, async ({ page }) => {
	await openProject(page, 'alpha');
	await newTab(page, 'Fake Claude');
	const composer = page.getByRole('textbox', { name: 'Composer', exact: true });
	await expect(composer).toBeVisible();
	await newTab(page, 'Terminal');
	await expect(page.locator('main .view .terminal:visible')).toBeVisible();
	const settings = await openSettings(page, 'Appearance');
	for (const name of ['Chat tabs', 'Other tabs']) {
		await settings.getByRole('radiogroup', { name }).getByRole('radio', { name: 'Project rail' }).click();
	}
	await settings.getByRole('button', { name: 'Close', exact: true }).click();
	await closeSheet(page);
	await expect(page.locator('main .strip')).toHaveCount(0);
	const rail = await showProjects(page);
	await rail.getByRole('list', { name: 'Tabs in alpha' }).getByRole('button', { name: /^Fake Claude/ }).click();
	await expect(rail).toBeHidden();
	await expect(composer).toBeVisible();
	await (await showProjects(page)).getByRole('button', { name: 'New Tab', exact: true }).click();
	await expect(page.getByRole('dialog', { name: 'New Tab', exact: true })).toBeVisible();
	await expect(rail).toBeHidden();
});
