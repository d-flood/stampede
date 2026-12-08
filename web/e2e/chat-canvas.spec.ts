import type { ClientMessage, ServerMessage } from '#lib/device.svelte.ts';
import { expect, test } from './fixtures.ts';
import { mkdirSync, writeFileSync } from 'node:fs';
import { closeProject, closeTab, expectCurrent, newTab, openProject, tabCount } from './shell.ts';

test('a chat canvas opens beside its chat, follows edits, and keeps versions', async ({ page }, { project, repeatEachIndex }) => {
	let chatId = '';
	const errors: Extract<ClientMessage, { type: 'chat.render.error' }>[] = [];
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		socket.onMessage((data) => {
			if (typeof data === 'string') {
				const message: ClientMessage = JSON.parse(data);
				if (message.type === 'chat.render.error') errors.push(message);
			}
			server.send(data);
		});
		server.onMessage((data) => {
			if (typeof data !== 'string') return socket.send(data);
			const message: ServerMessage = JSON.parse(data);
			if (message.type === 'chat.created') chatId = message.chat.id;
			if (message.type === 'chat.items' && message.chatId === chatId) {
				socket.send(JSON.stringify({ ...message, items: [{ kind: 'canvas', canvas: `${chatId}/report.html`, added: 1, removed: 0, write: true }] }));
			} else socket.send(data);
		});
	});
	const name = `canvas-${project.name}-${repeatEachIndex}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`, { recursive: true });
	await openProject(page, name);
	await newTab(page, 'Fake Claude');
	const card = page.getByText('Wrote canvas report');
	await expect(card).toBeVisible();
	const file = `${process.env.STAMPEDE_E2E_ROOT}/data/canvases/${chatId}/report.html`;
	writeFileSync(file, '<h1>First draft</h1>');
	const canvas = page.getByRole('region', { name: 'report' });
	const content = canvas.locator('iframe').contentFrame();
	const tab = page.getByRole('tab', { name: 'report' });
	if (project.name === 'desktop') {
		await expect(content.getByRole('heading', { name: 'First draft' })).toBeVisible();
		await expect(page.getByRole('tablist', { name: 'Right Tabs' }).getByRole('tab', { name: 'report' })).toHaveAttribute('aria-selected', 'true');
		await expect(card).toBeVisible();
	} else {
		await expect.poll(() => tabCount(page)).toBe(2);
		await expectCurrent(page, 'report', false);
		await page.getByRole('button', { name: 'Open', exact: true }).click();
		await expect(content.getByRole('heading', { name: 'First draft' })).toBeVisible();
	}
	await expect(canvas.locator('iframe')).toHaveAttribute('sandbox', 'allow-scripts');
	const long = (heading: string) => `<h1>${heading}</h1><div style="height:3000px"></div>`;
	writeFileSync(file, long('Second draft') + `<script>throw Error("broken canvas")</script>`);
	await expect(content.getByRole('heading', { name: 'Second draft' })).toBeVisible();
	await expect(canvas.getByText('v2 of 2')).toBeVisible();
	await expect(canvas.getByRole('alert')).toContainText('broken canvas');
	await expect.poll(() => errors).toEqual([{ type: 'chat.render.error', chatId, canvas: 'report', version: 2, message: expect.stringContaining('broken canvas') }]);
	await expect.poll(() => content.locator('html').evaluate(() => document.readyState)).toBe('complete');
	await content.locator('html').evaluate(() => new Promise<void>((resolve) => {
		addEventListener('scroll', () => resolve(), { once: true });
		scrollTo(0, 1200);
	}));
	writeFileSync(file, long('Third draft'));
	await expect(canvas.getByText('v3 of 3')).toBeVisible();
	await expect(content.getByRole('heading', { name: 'Third draft' })).toBeAttached();
	await expect.poll(() => content.locator('html').evaluate(() => scrollY)).toBe(1200);
	await canvas.getByRole('button', { name: 'Previous version' }).click();
	await expect(content.getByRole('heading', { name: 'Second draft' })).toBeAttached();
	await expect(canvas.getByRole('alert')).toContainText('broken canvas');
	await expect.poll(() => errors).toHaveLength(2);
	expect(errors[1]).toEqual(errors[0]);
	writeFileSync(file, long('Fourth draft'));
	await expect(canvas.getByText('v2 of 4')).toBeVisible();
	await expect(content.getByRole('heading', { name: 'Second draft' })).toBeAttached();
	await canvas.getByRole('button', { name: 'Next version' }).click();
	await canvas.getByRole('button', { name: 'Next version' }).click();
	await expect(content.getByRole('heading', { name: 'Fourth draft' })).toBeAttached();
	await expect(canvas.getByRole('button', { name: 'Next version' })).toBeDisabled();
	await page.reload();
	await expect(content.getByRole('heading', { name: 'Fourth draft' })).toBeAttached();
	await closeTab(page, 'report');
	await expect(tab).not.toBeVisible();
	await page.getByRole('region', { name: 'Canvases' }).getByRole('button', { name: 'report' }).click();
	await expect(content.getByRole('heading', { name: 'Fourth draft' })).toBeAttached();
	await expectCurrent(page, 'report');
	await closeProject(page, name);
});

test('a canvas written without Write or Edit still reaches the tray and opens from a link', { tag: '@desktop' }, async ({ page }, { project, repeatEachIndex }) => {
	let chatId = '';
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data === 'string') {
				const message: ServerMessage = JSON.parse(data);
				if (message.type === 'chat.created') chatId = message.chat.id;
			}
			socket.send(data);
		});
	});
	const name = `scripted-canvas-${project.name}-${repeatEachIndex}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`, { recursive: true });
	await openProject(page, name);
	await newTab(page, 'Fake Claude');
	await expect.poll(() => chatId).not.toBe('');
	const directory = `${process.env.STAMPEDE_E2E_ROOT}/data/canvases/${chatId}`;
	mkdirSync(directory, { recursive: true });
	writeFileSync(`${directory}/sketch.html`, '<h1>Scripted</h1>');
	const tray = page.getByRole('region', { name: 'Canvases' }).getByRole('button', { name: 'sketch' });
	await expect(tray).toBeVisible();
	await page.reload();
	await expect(tray).toBeVisible();
	const panel = page.getByRole('tabpanel').filter({ has: page.getByRole('textbox', { name: 'Composer' }) });
	await panel.getByRole('textbox', { name: 'Composer' }).fill(`[Watch it](<${directory}/sketch.html>)`);
	await panel.getByRole('button', { name: 'Send' }).click();
	await panel.getByRole('link', { name: 'Watch it' }).click();
	await expect(page.getByRole('region', { name: 'sketch' }).locator('iframe').contentFrame().getByRole('heading', { name: 'Scripted' })).toBeVisible();
	await closeProject(page, name);
});
