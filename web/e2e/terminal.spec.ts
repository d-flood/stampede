import { expect, test } from './fixtures.ts';
import { hostCommand, expectShown, newTab, openNewTab, openProject, openSettings, screen, shellPrompt, showProjects, terminalCommand } from './shell.ts';
import { existsSync, writeFileSync } from 'node:fs';

test('a hidden Terminal displays output received while another Tab was active', { tag: '@desktop' }, async ({ page }) => {
	await openProject(page, 'alpha');
	const tabs = page.getByRole('tablist', { name: 'Tabs' }).getByRole('tab');
	await newTab(page, 'Terminal');
	await terminalCommand(page, hostCommand(
		'echo waiting; while test ! -f release-output; do sleep 0.02; done; seq 1 40; touch output-done',
		'echo waiting; while (!(Test-Path release-output)) { Start-Sleep -Milliseconds 20 }; 1..40; New-Item output-done'
	));
	await expect.poll(() => screen(page)).toMatch(/^waiting$/m);
	await newTab(page, 'Terminal');
	await expect(tabs).toHaveCount(2);
	await expect(tabs.first()).toHaveAttribute('aria-selected', 'false');
	await shellPrompt(page);
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/alpha`;
	writeFileSync(`${root}/release-output`, '');
	await expect.poll(() => existsSync(`${root}/output-done`)).toBe(true);
	await tabs.first().click();
	await expect.poll(() => screen(page)).toMatch(/^40$/m);
});

test('a Terminal runs echo hi and a deep link reveals its Tab', async ({ page }, { project }) => {
	let target: { id: string; owner: { project: string } } | undefined;
	page.on('websocket', (socket) => socket.on('framereceived', ({ payload }) => {
		if (typeof payload !== 'string') return;
		const message = JSON.parse(payload);
		if (message.type === 'terminal.created') target = message.terminal;
	}));
	const fixture = project.name === 'desktop' ? 'alpha' : 'beta';
	await openProject(page, fixture);
	await newTab(page, 'Terminal');
	await shellPrompt(page);
	if (project.name === 'pixel') await page.getByRole('tabpanel').locator('.terminal:visible').click();
	await page.keyboard.type('echo hi');
	await page.keyboard.press('Enter');
	await expect.poll(() => screen(page)).toMatch(/^hi$/m);
	await expect.poll(() => target).toBeDefined();
	const { id, owner } = target!;
	await expectShown(page, id);
	const saved = page.waitForResponse((response) => {
		const request = response.request();
		return request.method() === 'PUT' && response.ok() && request.url().endsWith('/layout')
			&& request.postDataJSON().projects?.[owner.project]?.active?.kind === 'chat';
	});
	await newTab(page, 'Fake Claude');
	await expectShown(page, id, false);
	await saved;
	if (project.name === 'pixel') {
		await showProjects(page);
		await page.getByRole('button', { name: 'Drawer', exact: true }).click();
	} else await page.keyboard.press('Control+Backquote');
	const drawer = page.getByRole('region', { name: 'Drawer', includeHidden: true });
	await expect.poll(() => drawer.evaluate((element) => getComputedStyle(element).transform)).toBe('none');
	await page.goto(`/?project=${owner.project}&tab=${id}`);
	await expect(drawer).toHaveAttribute('inert', '');
	await expect.poll(() => drawer.evaluate((element) => element.getBoundingClientRect().bottom)).toBeLessThanOrEqual(0);
	await expectShown(page, id);
});

test.describe('Stampede Work', () => {
	test.use({ edition: 'work' });

	test('New Terminal opens from Advanced, search and the shortcut in a Project and the Drawer', { tag: '@desktop' }, async ({ page }) => {
		await openProject(page, 'alpha');
		const drawer = page.getByRole('region', { name: 'Drawer' });
		const project = page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab');
		const search = async () => {
			await page.keyboard.press('Control+Shift+K');
			await page.getByRole('dialog', { name: 'Command Palette' }).getByRole('combobox').fill('New Terminal');
			await page.getByRole('option', { name: 'New Terminal' }).click();
		};
		const typed = async (name: string) => {
			// The Terminal shown before this one already printed "typed".
			await expect.poll(() => screen(page), { timeout: 15_000 }).toMatch(/^(?![^]*typed)[^]*[>$#]\s*$/);
			await expect.poll(() => page.evaluate(() => window.terminal?.element?.contains(document.activeElement))).toBe(true);
			await page.keyboard.type(`echo ${name}-$(echo typed)`);
			await page.keyboard.press('Enter');
			await expect.poll(() => screen(page)).toMatch(new RegExp(`^${name}-typed$`, 'm'));
		};

		await newTab(page, 'New Terminal');
		await typed('advanced');
		await search();
		await expect(project).toHaveCount(2);
		await typed('search');
		await page.keyboard.press('Control+Shift+T');
		await expect(project).toHaveCount(3);
		await typed('shortcut');
		const selected = (await project.and(page.getByRole('tab', { selected: true })).getAttribute('data-tab'))!;

		await page.keyboard.press('Control+Backquote');
		await drawer.getByRole('button', { name: 'New Drawer Tab' }).click();
		await page.getByRole('menuitem', { name: 'New Terminal', exact: true }).click();
		await expect(drawer.getByRole('tab')).toHaveCount(1);
		await typed('drawer');
		await search();
		await expect(drawer.getByRole('tab')).toHaveCount(2);
		await typed('drawer-search');
		await page.keyboard.press('Control+Shift+T');
		await expect(drawer.getByRole('tab')).toHaveCount(3);
		await typed('drawer-shortcut');
		await expect(project).toHaveCount(3);
		await expectShown(page, selected);
	});

	test('promoting Terminal stays on one Device and survives switching Edition', { tag: '@desktop' }, async ({ page, browser, baseURL }) => {
		await openProject(page, 'alpha');
		const settings = await openSettings(page, 'General');
		await settings.getByRole('switch', { name: 'Terminal in New Tab' }).click();
		const edition = settings.getByRole('radiogroup', { name: 'Edition' });
		for (const name of ['Stampede', 'Stampede Work']) {
			await edition.getByRole('radio', { name, exact: true }).click();
			await expect(edition.getByRole('radio', { name, exact: true })).toHaveAttribute('aria-checked', 'true');
		}
		await page.reload();
		const launchpad = page.getByRole('region', { name: 'alpha', exact: true });
		await expect(launchpad.getByRole('button', { name: /^Terminal/ })).toBeVisible();

		const phone = await browser.newPage({ baseURL, viewport: { width: 412, height: 839 }, hasTouch: true, isMobile: true });
		await openProject(phone, 'alpha');
		const sheet = await openNewTab(phone);
		await expect(sheet.getByRole('region', { name: 'Advanced' }).getByRole('button', { name: 'New Terminal' })).toBeVisible();
		await expect(phone.getByRole('button', { name: 'Terminal', exact: true })).toHaveCount(0);
		await phone.close();
	});
});
