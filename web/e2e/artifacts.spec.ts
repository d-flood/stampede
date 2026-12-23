import { expect, test } from './fixtures.ts';
import { mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createServer } from 'node:http';
import type { Page } from '@playwright/test';
import type { AddressInfo } from 'node:net';
import type { ClientMessage } from '#lib/device.svelte.ts';
import type { Layout } from '#lib/layout.ts';
import { closeProject, newTab, openProject, showSidebar } from './shell.ts';

async function openArtifact(page: Page, name: string, title = name) {
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('radio', { name: 'Artifacts', exact: true }).click();
	await sidebar.getByRole('list', { name: 'Artifacts' }).getByRole('button', { name: title, exact: true }).click();
	return page.getByRole('region', { name: title, exact: true });
}

test('An Artifact serves its own files on its own origin, kept from the Host API and the internet until allowed', { tag: '@desktop' }, async ({ page, browser, baseURL }) => {
	const project = `${process.env.STAMPEDE_E2E_ROOT}/projects/artifact-store`;
	const folder = join(project, '.stampede/artifacts');
	const artifact = join(folder, 'quiz');
	const other = join(folder, 'survey');
	mkdirSync(artifact, { recursive: true });
	mkdirSync(other);
	const html = '<!doctype html><meta charset="utf-8"><title>Quiz</title><h1>Loading</h1><img alt="Logo" src="logo.svg"><a href="v2.html">Version 2</a><output></output><button>Save progress</button><script src="app.js"></script>';
	const app = `
		document.querySelector('h1').textContent = 'Quiz ready';
		const progress = document.querySelector('output');
		stampede.store.get('progress').then(value => progress.textContent = value === undefined ? 'New' : String(value));
		document.querySelector('button').onclick = async () => {
			await stampede.store.set('progress', 3);
			progress.textContent = 'Saved';
		};
	`;
	writeFileSync(join(artifact, 'index.html'), html);
	writeFileSync(join(artifact, 'v2.html'), html.replace('<title>', '<meta name="stampede-store-version" content="2"><title>'));
	writeFileSync(join(artifact, 'app.js'), app);
	writeFileSync(join(artifact, 'logo.svg'), '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="teal"/></svg>');
	writeFileSync(join(other, 'index.html'), `<output></output><script>stampede.store.get('progress').then(v => document.querySelector('output').textContent = String(v))</script>`);
	const entries = () => readdirSync(folder, { recursive: true, encoding: 'utf8' }).sort();
	const before = new Set(entries());
	const outside = createServer((_request, response) => response.writeHead(200, { 'Access-Control-Allow-Origin': '*' }).end('outside'));
	await new Promise<void>((resolve) => outside.listen(0, '127.0.0.1', resolve));
	const outsideUrl = `http://127.0.0.1:${(outside.address() as AddressInfo).port}/`;
	try {
		await openProject(page, 'artifact-store');
		const tab = await openArtifact(page, 'quiz', 'Quiz');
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

		await expect(frame.locator('output')).toHaveText('New');
		await frame.getByRole('button', { name: 'Save progress' }).click();
		await expect(frame.locator('output')).toHaveText('Saved');
		await tab.getByRole('button', { name: 'Reload Artifact' }).click();
		await expect(frame.locator('output')).toHaveText('3');
		const device = await browser.newPage({ baseURL: baseURL!.replace('127.0.0.1', 'localhost') });
		try {
			await openProject(device, 'artifact-store');
			const second = (await openArtifact(device, 'quiz', 'Quiz')).frameLocator('iframe');
			await expect(second.locator('output')).toHaveText('3');
			await second.getByRole('link', { name: 'Version 2' }).click();
			await expect(second.locator('output')).toHaveText('New');
			await second.getByRole('button', { name: 'Save progress' }).click();
			await expect(second.locator('output')).toHaveText('Saved');
		} finally {
			await device.close();
		}

		const survey = (await openArtifact(page, 'survey')).frameLocator('iframe');
		await expect(survey.locator('output')).toHaveText('undefined');

		const id = readFileSync(join(process.env.STAMPEDE_E2E_ROOT!, 'data/host-id'), 'utf8').slice(0, 6);
		const file = join('quiz.state', `Stampede-${id}.json`);
		expect(entries().filter(entry => !before.has(entry))).toEqual(['quiz.state', file]);
		expect(readFileSync(join(folder, file), 'utf8').trim()).toBe(JSON.stringify({ '1': { progress: 3 }, '2': { progress: 3 } }, null, 2));
	} finally {
		outside.close();
	}
});

test('An artifact is listed in Artifacts instead of Files, keeps the place it is dragged to, opens as a working page, and brings the section to a repository', { tag: '@desktop' }, async ({ page }) => {
	const project = `${process.env.STAMPEDE_E2E_ROOT}/projects/artifacts`;
	for (const [name, title] of [['review', 'March review'], ['quiz', 'Week 4 quiz']]) {
		mkdirSync(join(project, '.stampede/artifacts', name), { recursive: true });
		writeFileSync(join(project, '.stampede/artifacts', name, 'index.html'), `<!doctype html><title>${title}</title><h1>${title} ready</h1>`);
	}
	writeFileSync(join(project, 'notes.md'), '# Notes');
	await openProject(page, 'artifacts');
	const sidebar = await showSidebar(page);
	const tree = sidebar.getByRole('group', { name: 'File tree' });
	await expect(tree.getByRole('button', { name: 'notes.md', exact: true })).toBeVisible();
	await expect(tree.getByRole('button', { name: '.stampede', exact: true })).toHaveCount(0);

	const section = sidebar.getByRole('radio', { name: 'Artifacts', exact: true });
	await section.click();
	const rows = sidebar.getByRole('list', { name: 'Artifacts' }).getByRole('listitem');
	await expect(rows).toHaveCount(2);
	const names = () => rows.evaluateAll((items) => items.map((item) => item.getAttribute('aria-label')));
	const [top, bottom] = await names();
	const reordered = page.waitForResponse((response) =>
		response.request().method() === 'PUT' && response.ok() && response.url().endsWith('/artifacts/order'));
	const [above, below] = [(await rows.nth(0).boundingBox())!, (await rows.nth(1).boundingBox())!];
	await page.mouse.move(below.x + below.width / 2, below.y + below.height / 2);
	await page.mouse.down();
	await page.mouse.move(below.x + below.width / 2, above.y + 2, { steps: 8 });
	await page.mouse.up();
	await reordered;
	await expect.poll(names).toEqual([bottom, top]);
	await page.reload();
	await section.click();
	await expect.poll(names).toEqual([bottom, top]);

	await rows.getByRole('button', { name: 'March review', exact: true }).click();
	const review = page.getByRole('region', { name: 'March review', exact: true });
	await expect(review.frameLocator('iframe').getByRole('heading')).toHaveText('March review ready');
	await expect.poll(() => page.evaluate(async () => {
		const layout: Layout = await (await fetch(`/api/devices/${sessionStorage.getItem('deviceId')}/layout`)).json();
		return layout?.focusedProject && layout.projects[layout.focusedProject]?.active;
	})).toEqual({ kind: 'artifact', path: '.stampede/artifacts/review' });
	const index = join(project, '.stampede/artifacts/review/index.html');
	rmSync(index);
	await page.reload();
	await expect(page.getByRole('region', { name: 'review', exact: true }).getByRole('alert')).toBeVisible();
	writeFileSync(index, '<!doctype html><title>March review</title><h1>March review back</h1>');
	await expect(review.frameLocator('iframe').getByRole('heading')).toHaveText('March review back');

	await openProject(page, 'alpha');
	const repository = (await showSidebar(page)).getByRole('radiogroup', { name: 'Sections' });
	await expect(repository.getByRole('radio', { name: 'Git', exact: true })).toBeVisible();
	await expect(repository.getByRole('radio', { name: 'Artifacts', exact: true })).toHaveCount(0);
	const artifacts = `${process.env.STAMPEDE_E2E_ROOT}/projects/alpha/.stampede/artifacts`;
	mkdirSync(join(artifacts, 'quiz'), { recursive: true });
	writeFileSync(join(artifacts, 'quiz', 'index.html'), '<title>Quiz</title>');
	await expect(repository.getByRole('radio', { name: 'Artifacts', exact: true })).toBeVisible();
	rmSync(artifacts, { recursive: true });
	await expect(repository.getByRole('radio', { name: 'Artifacts', exact: true })).toHaveCount(0);
});

test('An artifact a shown Chat makes opens beside it and sends its script error to that Chat', { tag: '@desktop' }, async ({ page }, { repeatEachIndex }) => {
	let chatId = '';
	const errors: Extract<ClientMessage, { type: 'chat.render.error' }>[] = [];
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		socket.onMessage((data) => {
			if (typeof data === 'string' && JSON.parse(data).type === 'chat.render.error') errors.push(JSON.parse(data));
			server.send(data);
		});
		server.onMessage((data) => {
			if (typeof data === 'string' && JSON.parse(data).type === 'chat.created') chatId = JSON.parse(data).chat.id;
			socket.send(data);
		});
	});
	const name = `made-${repeatEachIndex}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`, { recursive: true });
	await openProject(page, name);
	await newTab(page, 'Fake Claude Artifact');
	const panel = page.getByRole('tabpanel').filter({ has: page.getByRole('textbox', { name: 'Composer' }) });
	await panel.getByRole('textbox', { name: 'Composer' }).fill('Make a quiz.');
	await panel.getByRole('button', { name: 'Send' }).click();
	const quiz = page.getByRole('region', { name: 'Quiz', exact: true });
	const heading = quiz.frameLocator('iframe').getByRole('heading');
	await expect(heading).toHaveText('Ready');
	await expect(page.getByRole('tablist', { name: 'Right Tabs' }).getByRole('tab', { name: 'Quiz' })).toHaveAttribute('aria-selected', 'true');
	await expect(quiz.getByRole('alert')).toContainText('missingQuiz');
	await expect.poll(() => errors[0]).toEqual({ type: 'chat.render.error', chatId, artifact: '.stampede/artifacts/quiz', message: expect.stringContaining('missingQuiz') });
	await panel.getByRole('textbox', { name: 'Composer' }).click();
	await heading.click();
	await heading.evaluate(() => {
		window.addEventListener('keydown', (event) => {
			if (event.key === 'w') console.log('Close prevented', event.defaultPrevented);
		}, true);
	});
	const handled = page.waitForEvent('console', (message) => message.text().startsWith('Close prevented'));
	await page.keyboard.press('Control+w');
	expect((await handled).text()).toBe('Close prevented true');
	await expect(quiz).toHaveCount(0);
	await expect(panel).toBeVisible();
	await closeProject(page, name);
});
