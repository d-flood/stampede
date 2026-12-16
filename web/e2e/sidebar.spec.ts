import { expect, test } from './fixtures.ts';
import { newTab, openProject, openSettings, showSidebar } from './shell.ts';

test('desktop Sidebar resizes within its limits and keeps width and focus when toggled', { tag: '@desktop' }, async ({ page }) => {
	await openProject(page, 'alpha');
	const sidebar = await showSidebar(page);
	const resizer = page.getByRole('separator', { name: 'Resize sidebar' });
	const initial = (await sidebar.boundingBox())!;
	const handle = (await resizer.boundingBox())!;
	await page.mouse.move(handle.x + handle.width / 2, handle.y + 200);
	await page.mouse.down();
	await page.mouse.move(handle.x + handle.width / 2 + 120, handle.y + 200, { steps: 8 });
	await expect.poll(async () => (await sidebar.boundingBox())?.width).toBe(initial.width + 120);
	await page.mouse.up();
	await page.mouse.move(900, 400);
	await expect.poll(async () => (await sidebar.boundingBox())?.width).toBe(initial.width + 120);

	const docked = sidebar.getByRole('button', { name: 'Sidebar', exact: true });
	const strip = page.getByRole('main').getByRole('button', { name: 'Sidebar', exact: true });
	await expect(strip).toHaveCount(0);
	const [panel, corner] = [(await sidebar.boundingBox())!, (await docked.boundingBox())!];
	expect(panel.x + panel.width - (corner.x + corner.width)).toBeLessThan(12);
	expect(corner.y - panel.y).toBeLessThan(12);

	await docked.focus();
	await page.keyboard.press('Enter');
	await expect(sidebar).toBeHidden();
	await expect(strip).toBeFocused();
	await page.keyboard.press('Enter');
	await expect(sidebar).toBeVisible();
	await expect(strip).toHaveCount(0);
	await expect(docked).toBeFocused();

	await expect.poll(async () => (await sidebar.boundingBox())?.width).toBe(initial.width + 120);
	await resizer.focus();
	await page.keyboard.press('ArrowLeft');
	await expect(resizer).toHaveAttribute('aria-valuenow', String(initial.width + 120 - 16));
	await page.keyboard.press('Home');
	await expect(resizer).toHaveAttribute('aria-valuenow', '160');
	const sections = sidebar.getByRole('radiogroup', { name: 'Sections' });
	await expect.poll(() => sections.evaluate((element) => {
		const bounds = element.getBoundingClientRect();
		const buttons = [...element.querySelectorAll('button')].map((button) => button.getBoundingClientRect());
		return buttons.every((button) => button.left >= bounds.left && button.right <= bounds.right)
			&& buttons.at(-1)!.top > buttons[0].top;
	})).toBe(true);
	await sections.getByRole('radio', { name: 'Epics', exact: true }).click();
	await expect(sections.getByRole('radio', { name: 'Epics', exact: true })).toHaveAttribute('aria-checked', 'true');
	const usage = sidebar.getByRole('region', { name: 'Usage windows' });
	for (const name of ['Claude', 'Codex']) {
		const agent = usage.getByRole('group', { name, exact: true });
		await expect(agent.locator('.brand svg')).toBeVisible();
		await expect(agent.getByRole('meter')).toHaveCount(2);
	}
	await expect.poll(() => usage.getByRole('group').evaluateAll(([claude, codex]) => {
		const first = claude.getBoundingClientRect();
		const second = codex.getBoundingClientRect();
		return first.bottom <= second.top && first.height > 0 && second.height > 0;
	})).toBe(true);
	await expect(usage.locator('[title]')).toHaveCount(0);
	const trigger = usage.getByRole('button', { name: 'Usage details' });
	await trigger.hover();
	const tooltip = page.getByRole('tooltip');
	await expect(tooltip.locator('.countdown')).toHaveCount(4);
	await expect.poll(() => tooltip.evaluate((element) => {
		const bounds = element.getBoundingClientRect();
		return bounds.left >= 0 && bounds.right <= innerWidth && bounds.top >= 0 && bounds.bottom <= innerHeight;
	})).toBe(true);
	await page.keyboard.press('Escape');
	await expect(tooltip).toBeHidden();
	await trigger.focus();
	await page.keyboard.press('Enter');
	const details = page.getByRole('dialog', { name: 'Usage details' });
	await expect(details.locator('.countdown')).toHaveCount(4);
	await page.keyboard.press('Escape');
	await expect(details).toBeHidden();
	await resizer.focus();
	await page.mouse.move(900, 400);
	await expect.poll(() => usage.locator('.row').evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
	const edge = (await resizer.boundingBox())!;
	await page.mouse.move(edge.x + edge.width / 2, edge.y + 200);
	await page.mouse.down();
	await page.mouse.move(0, 200);
	await expect(resizer).toHaveAttribute('aria-valuenow', '160');
	await page.mouse.move(1200, 200);
	await expect(resizer).toHaveAttribute('aria-valuenow', '640');
	await page.mouse.up();
	await expect(usage.getByRole('meter')).toHaveCount(4);
	await expect.poll(async () => (await page.locator('main').boundingBox())!.width).toBeGreaterThan(500);
	await page.setViewportSize({ width: 800, height: 800 });
	await expect(resizer).toHaveAttribute('aria-valuemax', '480');
	await expect(resizer).toHaveAttribute('aria-valuenow', '480');
	await page.reload();
	await expect(resizer).toHaveAttribute('aria-valuenow', '480');
	await page.setViewportSize({ width: 1280, height: 800 });
	await expect(resizer).toHaveAttribute('aria-valuenow', '640');
});

test('a saved Changes section reopens as Git', { tag: '@desktop' }, async ({ page }) => {
	await openProject(page, 'alpha');
	const sections = (await showSidebar(page)).getByRole('radiogroup', { name: 'Sections' });
	await sections.getByRole('radio', { name: 'Compare', exact: true }).click();
	await page.route('**/api/devices/*/layout', async (route) => {
		if (route.request().method() !== 'GET') return route.fallback();
		const response = await route.fetch();
		await route.fulfill({ response, json: { ...(await response.json()), sidebar: { open: true, section: 'changes' } } });
	});
	await page.reload();
	await expect(sections.getByRole('radio', { name: 'Git', exact: true })).toHaveAttribute('aria-checked', 'true');
});

test.describe('Stampede Work', () => {
	test.use({ edition: 'work' });

	test('keeps Project sections and Usage while hiding Host-level developer tools', { tag: '@desktop' }, async ({ page }) => {
		const fetched: string[] = [];
		page.on('request', (request) => fetched.push(request.url()));

		await openProject(page, 'beta');
		const sidebar = await showSidebar(page);
		const sections = sidebar.getByRole('radiogroup', { name: 'Sections' });
		await expect(sections.getByRole('radio')).toHaveText(['Files', 'Artifacts']);
		await expect(sidebar.getByRole('region', { name: 'Usage windows' })).toBeVisible();

		await expect(page.getByRole('button', { name: /Terminal/ })).toHaveCount(0);
		await expect(page.getByRole('button', { name: /Browser/ })).toHaveCount(0);
		await page.getByRole('button', { name: 'New Tab' }).click();
		const menu = page.getByRole('menu');
		await expect(menu.getByRole('menuitem', { name: /Open file/ })).toBeVisible();
		await expect(menu.getByRole('menuitem', { name: /Terminal/ })).toHaveCount(0);
		await expect(menu.getByRole('menuitem', { name: /Browser/ })).toHaveCount(0);
		await page.keyboard.press('Escape');

		await page.keyboard.press('Control+Backquote');
		await page.getByRole('region', { name: 'Drawer' }).getByRole('button', { name: 'New Drawer Tab' }).click();
		await expect(menu.getByRole('menuitem', { name: 'Fake Claude', exact: true })).toBeVisible();
		await expect(menu.getByRole('menuitem', { name: /Terminal/ })).toHaveCount(0);
		await page.keyboard.press('Escape');
		await page.keyboard.press('Control+Backquote');

		await openProject(page, 'alpha');
		await expect(sections.getByRole('radio', { name: 'Git', exact: true })).toBeVisible();
		await expect(sections.getByRole('radio', { name: 'Compare', exact: true })).toBeVisible();
		await expect(sections.getByRole('radio', { name: 'Epics', exact: true })).toBeVisible();
		await expect(sections.getByRole('radio', { name: 'Artifacts', exact: true })).toHaveCount(0);

		const width = await sidebar.evaluate((element) => element.clientWidth);
		const file = sidebar.getByRole('button', { name: 'greeting.ts', exact: true });
		await expect(file).toHaveCSS('height', '33px');
		const dialog = await openSettings(page, 'Appearance');
		await dialog.getByRole('switch', { name: 'Compact lists' }).click();
		await page.keyboard.press('Escape');
		await expect(file).toHaveCSS('height', '24px');
		await page.reload();
		await expect(file).toHaveCSS('height', '24px');
		await openSettings(page, 'General');
		const edition = dialog.getByRole('radiogroup', { name: 'Edition' });
		await expect(edition.getByRole('radio', { name: 'Stampede Work', exact: true })).toHaveAttribute('aria-checked', 'true');
		await edition.getByRole('radio', { name: 'Stampede', exact: true }).click();
		await expect(edition.getByRole('radio', { name: 'Stampede', exact: true })).toHaveAttribute('aria-checked', 'true');

		await page.keyboard.press('Escape');
		await expect(dialog).toBeHidden();
		await expect(file).toHaveCSS('height', '24px');
		await expect(file).toHaveCSS('font-size', '14px');
		await expect(sidebar).toHaveCSS('width', `${width}px`);
		await newTab(page, 'Terminal');
		const terminal = page.getByRole('tablist', { name: 'Tabs' }).getByRole('tab');
		await expect(terminal).toHaveCount(1);
		const id = await terminal.getAttribute('data-tab');
		expect(id).toBeTruthy();

		await page.getByRole('button', { name: 'Settings' }).click();
		await edition.getByRole('radio', { name: 'Stampede Work', exact: true }).click();
		await expect(edition.getByRole('radio', { name: 'Stampede Work', exact: true })).toHaveAttribute('aria-checked', 'true');
		await page.keyboard.press('Escape');
		await expect(dialog).toBeHidden();
		await expect(terminal).toHaveCount(0);
		await page.getByRole('button', { name: 'New Tab' }).click();
		await expect(menu.getByRole('menuitem', { name: /Terminal/ })).toHaveCount(0);
		await page.keyboard.press('Escape');

		await page.getByRole('button', { name: 'Settings' }).click();
		await edition.getByRole('radio', { name: 'Stampede', exact: true }).click();
		await expect(edition.getByRole('radio', { name: 'Stampede', exact: true })).toHaveAttribute('aria-checked', 'true');
		await page.keyboard.press('Escape');
		await expect(dialog).toBeHidden();
		await expect(terminal).toHaveAttribute('data-tab', id!);
		expect(fetched.some((url) => /\/Browser\./.test(url))).toBe(false);
	});
});
