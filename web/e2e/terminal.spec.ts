import { expect, test } from './fixtures.ts';
import { hostCommand, expectShown, newTab, openProject, screen, showProjects } from './shell.ts';
import { existsSync, writeFileSync } from 'node:fs';

test('a hidden Terminal displays output received while another Tab was active', { tag: '@desktop' }, async ({ page }) => {
	await openProject(page, 'alpha');
	const tabs = page.getByRole('tablist', { name: 'Tabs' }).getByRole('tab');
	for (let index = 0; index < 2; index++) {
		await newTab(page, 'Terminal');
		await expect(tabs).toHaveCount(index + 1);
		await expect.poll(() => screen(page)).toMatch(/\S/);
		if (index === 0) {
			await page.keyboard.type(hostCommand('while test ! -f release-output; do sleep 0.02; done; seq 1 40; touch output-done', 'while (!(Test-Path release-output)) { Start-Sleep -Milliseconds 20 }; 1..40; New-Item output-done'));
			await page.keyboard.press('Enter');
		}
	}
	await expect(tabs.first()).toHaveAttribute('aria-selected', 'false');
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
	await expect.poll(() => screen(page), { timeout: 15_000 }).toMatch(/\S/);
	if (project.name === 'pixel') await page.getByRole('tabpanel').locator('.terminal:visible').click();
	await page.keyboard.type(hostCommand('echo hi'));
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
