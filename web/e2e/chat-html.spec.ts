import type { ClientMessage, Item, ServerMessage } from '#lib/device.svelte.ts';
import { expect, test } from './fixtures.ts';
import type { WebSocketRoute } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { closeProject, newTab, openProject } from './shell.ts';

// Chromium shrinks an isolated frame by an emulated pixel density, so taps miss it.
test.use({ deviceScaleFactor: 1 });

const snippet: Item = {
	kind: 'html',
	title: 'Research workflow',
	html: `<style>
		.flow { display: grid; grid-template-columns: repeat(3, 1fr); gap: 12px; }
		.flow div { padding: 16px; background: #e0e7ff; color: #172554; border-radius: 8px; }
		@media (max-width: 500px) { .flow { grid-template-columns: 1fr; } }
	</style>
	<div class="flow"><div>Collect</div><div>Collate</div><div>Publish</div></div>
	<button onclick="document.querySelector('#more').hidden = !document.querySelector('#more').hidden">Details</button>
	<div id="more" hidden style="height:300px">Additional context</div>
	<script>
		try { parent.document.body.dataset.snippetEscaped = 'yes'; } catch { document.body.dataset.isolated = 'yes'; }
		fetch('/api/rigs').then(() => document.body.dataset.network = 'allowed').catch(() => document.body.dataset.network = 'blocked');
	</script>
	<script>const top = 1;</script>`
};

test('chat HTML is responsive, isolated, interactive, shows its script errors, and is restored on reload', async ({ page, context }, { project, repeatEachIndex }) => {
	let chatId = '';
	const errors: Extract<ClientMessage, { type: 'chat.render.error' }>[] = [];
	const sent: ClientMessage[] = [];
	const offline: Item = { kind: 'html', title: 'Offline error', html: '<button onclick="throw new Error(\'Offline script error\')">Fail</button>' };
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		socket.onMessage((data) => {
			if (typeof data === 'string') {
				const message: ClientMessage = JSON.parse(data);
				if (message.type === 'chat.render.error') errors.push(message);
				if (message.type === 'chat.send' || message.type === 'chat.render.error') sent.push(message);
			}
			server.send(data);
		});
		server.onMessage((data) => {
			if (typeof data !== 'string') return socket.send(data);
			const message: ServerMessage = JSON.parse(data);
			if (message.type === 'chat.created') chatId = message.chat.id;
			if (message.type === 'chat.items' && message.chatId === chatId) {
				socket.send(JSON.stringify({ ...message, items: project.name === 'desktop' ? [snippet, offline] : [snippet] }));
			} else socket.send(data);
		});
	});
	const name = `html-${project.name}-${repeatEachIndex}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`, { recursive: true });
	await openProject(page, name);
	await newTab(page, 'Fake Claude');
	const block = page.getByRole('region', { name: 'Research workflow' });
	const frame = block.locator('iframe');
	const content = frame.contentFrame();
	await expect(content.getByText('Collect', { exact: true })).toBeVisible();
	await expect(content.locator('body')).toHaveAttribute('data-isolated', 'yes');
	await expect(content.locator('body')).toHaveAttribute('data-network', 'blocked');
	await expect(page.locator('body')).not.toHaveAttribute('data-snippet-escaped');
	await expect(frame).toHaveAttribute('sandbox', 'allow-scripts');
	await expect(block.getByRole('alert')).toContainText("Identifier 'top' has already been declared");
	await expect.poll(() => errors).toEqual([{ type: 'chat.render.error', chatId, index: 0, message: expect.stringContaining("Identifier 'top' has already been declared") }]);
	await expect.poll(() => content.locator('.flow').evaluate((node) => getComputedStyle(node).gridTemplateColumns.split(' ').length)).toBe(project.name === 'pixel' ? 1 : 3);
	await expect.poll(async () => {
		const body = await content.locator('body').evaluate((node) => Math.ceil(node.getBoundingClientRect().height));
		return frame.evaluate((node, body) => Math.abs(node.clientHeight - Math.max(80, body)) <= 1, body);
	}).toBe(true);
	const initial = await frame.evaluate((node) => node.clientHeight);
	await content.getByRole('button', { name: 'Details' }).click();
	await expect.poll(() => frame.evaluate((node) => node.clientHeight)).toBeGreaterThan(initial + 250);
	await content.getByRole('button', { name: 'Details' }).click();
	await expect.poll(() => frame.evaluate((node) => node.clientHeight)).toBe(initial);
	const panel = page.getByRole('tabpanel').filter({ has: frame });
	await expect.poll(() => panel.evaluate((node) => node.scrollWidth <= node.clientWidth)).toBe(true);
	await block.getByRole('button', { name: 'Full screen', exact: true }).click();
	const preview = page.getByRole('dialog', { name: 'Research workflow' });
	const fullFrame = preview.locator('iframe');
	const fullContent = fullFrame.contentFrame();
	await expect(fullContent.getByText('Collect', { exact: true })).toBeVisible();
	await expect(preview.getByRole('alert')).toContainText("Identifier 'top' has already been declared");
	expect(errors).toHaveLength(1);
	await expect(fullFrame).toHaveAttribute('sandbox', 'allow-scripts');
	await expect(fullContent.locator('body')).toHaveAttribute('data-isolated', 'yes');
	await expect(fullContent.locator('body')).toHaveAttribute('data-network', 'blocked');
	await fullContent.getByRole('button', { name: 'Details' }).click();
	if (project.name === 'pixel') await page.setViewportSize({ width: 998, height: 448 });
	await expect.poll(() => preview.evaluate((node) => {
		const bounds = node.getBoundingClientRect();
		return bounds.x === 0 && bounds.y === 0 && bounds.width === innerWidth && bounds.height === innerHeight;
	})).toBe(true);
	await expect.poll(() => fullContent.locator('.flow').evaluate((node) => getComputedStyle(node).gridTemplateColumns.split(' ').length)).toBe(3);
	await expect.poll(() => fullFrame.evaluate((node) => {
		const bounds = node.getBoundingClientRect();
		return bounds.width === innerWidth && Math.abs(bounds.bottom - innerHeight) <= 1;
	})).toBe(true);
	await expect(fullContent.getByText('Additional context')).toBeVisible();
	await preview.getByRole('button', { name: 'Close full screen' }).click();
	await expect(preview).not.toBeVisible();
	if (project.name === 'desktop') await expect(block.getByRole('button', { name: 'Full screen', exact: true })).toBeFocused();
	if (project.name === 'pixel') await page.setViewportSize({ width: 448, height: 998 });
	await expect.poll(() => frame.evaluate((node) => node.clientHeight)).toBe(initial);
	await block.getByRole('button', { name: 'Full screen', exact: true }).click();
	await preview.getByRole('button', { name: 'Close full screen' }).press('Escape');
	await expect(preview).not.toBeVisible();
	await page.reload();
	await expect(content.getByText('Publish', { exact: true })).toBeVisible();
	if (project.name === 'desktop') {
		const offlineCard = page.getByRole('region', { name: 'Offline error' });
		await context.setOffline(true);
		const reconnecting = page.getByRole('status').filter({ hasText: 'Reconnecting…' });
		await expect(reconnecting).toBeVisible();
		await offlineCard.locator('iframe').contentFrame().getByRole('button', { name: 'Fail' }).click();
		await expect(offlineCard.getByRole('alert')).toContainText('Offline script error');
		await context.setOffline(false);
		await expect(reconnecting).toBeHidden();
		await page.getByRole('textbox', { name: 'Composer' }).fill('Fix the card');
		await page.getByRole('button', { name: 'Send', exact: true }).click();
		await expect.poll(() => sent.filter((message) => message.type === 'chat.send' || message.type === 'chat.render.error' && 'index' in message && message.index === 1).map(({ type }) => type)).toEqual(['chat.render.error', 'chat.send']);
	}
	await closeProject(page, name);
});

test('chat HTML that arrives while its Chat is hidden loads with layout once shown', { tag: '@desktop' }, async ({ page }, { repeatEachIndex }) => {
	let chatId = '';
	let route: WebSocketRoute;
	let items: Item[] = [];
	await page.routeWebSocket('**/ws', (socket) => {
		route = socket;
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data !== 'string') return socket.send(data);
			const message: ServerMessage = JSON.parse(data);
			if (message.type === 'chat.created') chatId = message.chat.id;
			socket.send(message.type === 'chat.items' && message.chatId === chatId ? JSON.stringify({ ...message, items }) : data);
		});
	});
	const name = `html-hidden-${repeatEachIndex}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`, { recursive: true });
	await openProject(page, name);
	await newTab(page, 'Fake Claude');
	const chat = page.getByRole('tab', { name: /^Fake Claude/ });
	await expect(chat).toHaveAttribute('aria-selected', 'true');
	await newTab(page, 'Terminal');
	await expect(chat).toHaveAttribute('aria-selected', 'false');
	items = [{ kind: 'html', title: 'Measured', html: '<script>document.body.dataset.width = String(innerWidth)</script>' }];
	route!.send(JSON.stringify({ type: 'chat.items', chatId, items }));
	await expect(page.locator('section[aria-label="Measured"]')).toBeAttached();
	await chat.click();
	const content = page.getByRole('region', { name: 'Measured' }).locator('iframe').contentFrame();
	await expect(content.locator('body')).toHaveAttribute('data-width', /^[1-9]/);
	await closeProject(page, name);
});
