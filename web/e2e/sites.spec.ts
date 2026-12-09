import { expect, test } from './fixtures.ts';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { openProject, showSidebar } from './shell.ts';

test('A Site serves its own files on its own origin, kept from the Host API and the internet until allowed', { tag: '@desktop' }, async ({ page, baseURL }) => {
	const site = `${process.env.STAMPEDE_E2E_ROOT}/projects/sites/quiz`;
	mkdirSync(site, { recursive: true });
	writeFileSync(`${site}/index.html`, '<!doctype html><meta charset="utf-8"><title>Quiz</title><h1>Loading</h1><img alt="Logo" src="logo.svg"><script src="app.js"></script>');
	writeFileSync(`${site}/app.js`, "document.querySelector('h1').textContent = 'Quiz ready';");
	writeFileSync(`${site}/logo.svg`, '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="teal"/></svg>');
	const outside = createServer((_request, response) => response.writeHead(200, { 'Access-Control-Allow-Origin': '*' }).end('outside'));
	await new Promise<void>((resolve) => outside.listen(0, '127.0.0.1', resolve));
	const outsideUrl = `http://127.0.0.1:${(outside.address() as AddressInfo).port}/`;
	try {
		await openProject(page, 'sites');
		const sidebar = await showSidebar(page);
		await sidebar.getByRole('button', { name: 'Actions for quiz', exact: true }).click();
		await page.getByRole('menuitem', { name: 'Open Site', exact: true }).click();
		const tab = page.getByRole('region', { name: 'quiz', exact: true });
		const frame = tab.frameLocator('iframe');
		await expect(frame.getByRole('heading')).toHaveText('Quiz ready');
		await expect.poll(() => frame.getByRole('img', { name: 'Logo' }).evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(40);
		expect(new URL((await tab.locator('iframe').getAttribute('src'))!).origin).not.toBe(new URL(page.url()).origin);
		const reach = (url: string) => frame.locator('body').evaluate((_body, url) => fetch(url).then((response) => response.text(), () => 'failed'), url);
		expect(await reach(`${baseURL}/api/version`)).toBe('failed');
		expect(await reach(outsideUrl)).toBe('failed');
		await tab.getByRole('switch', { name: 'Allow internet', exact: true }).click();
		await expect(tab.getByRole('switch', { name: 'Allow internet', exact: true })).toHaveAttribute('aria-checked', 'true');
		await expect.poll(() => reach(outsideUrl)).toBe('outside');
		expect(await reach(`${baseURL}/api/version`)).toBe('failed');
	} finally {
		outside.close();
	}
});
