import type { ClientMessage, Item, ServerMessage } from '#lib/device.svelte.ts';
import { expect, test } from './fixtures.ts';
import type { WebSocketRoute } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { closeProject, expectShown, newTab, openProject, openSettings, closeSheet, showTab } from './shell.ts';

test('chat follows messages until scrolled up and resumes at the bottom or on send', async ({ page }, { project, repeatEachIndex }) => {
	let route: WebSocketRoute;
	let chatId: string;
	const items: Item[] = [{ kind: 'text', text: 'Start\n\n' + 'A line of history.\n\n'.repeat(80), streaming: false, phase: 'commentary' }];
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		socket.onMessage((data) => {
			const message: ClientMessage | undefined = typeof data === 'string' ? JSON.parse(data) : undefined;
			if (message?.type !== 'chat.send') return server.send(data);
			socket.send(JSON.stringify({ type: 'chat.item', chatId, index: 4, item: { kind: 'user', text: message.text, images: 0 } }));
		});
		server.onMessage((data) => {
			if (typeof data !== 'string') return socket.send(data);
			const message: ServerMessage = JSON.parse(data);
			if (message.type === 'chat.created') { route = socket; chatId = message.chat.id; }
			socket.send(message.type === 'chat.items' && message.chatId === chatId ? JSON.stringify({ ...message, items }) : data);
		});
	});
	const name = `chat-scroll-${project.name}-${repeatEachIndex}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`);
	await openProject(page, name);
	await newTab(page, 'Fake Claude');
	const panel = page.locator('.panel[role="tabpanel"]:visible');
	const transcript = panel.locator('.transcript:visible');
	const distance = () => transcript.evaluate((node) => node.scrollHeight - node.scrollTop - node.clientHeight);
	await expect(panel.getByText('Start', { exact: true })).toBeAttached();
	await expect.poll(distance).toBeLessThan(2);

	async function append(index: number) {
		const item: Item = { kind: 'text', text: `Message ${index}\n\n` + 'New streaming line.\n\n'.repeat(20), streaming: true, phase: 'commentary' };
		route!.send(JSON.stringify({ type: 'chat.item', chatId: chatId!, index, item }));
		await expect(panel.getByText(`Message ${index}`, { exact: true })).toBeAttached();
	}

	await append(1);
	await expect.poll(distance).toBeLessThan(2);
	for (let lines = 21; lines <= 25; lines++) {
		route!.send(JSON.stringify({ type: 'chat.item', chatId: chatId!, index: 1, item: { kind: 'text', text: 'Message 1\n\n' + 'New streaming line.\n\n'.repeat(lines), streaming: true, phase: 'commentary' } }));
		await expect(panel.locator('.transcript p')).toHaveCount(82 + lines);
		await expect.poll(distance).toBeLessThan(2);
	}

	await scroll(false);
	await expect.poll(distance).toBeGreaterThan(250);
	const top = await transcript.evaluate((node) => node.scrollTop);
	await append(2);
	await expect.poll(() => transcript.evaluate((node) => node.scrollTop)).toBe(top);
	await expect.poll(distance).toBeGreaterThan(500);

	await scroll(true);
	await expect.poll(distance).toBeLessThan(2);
	await append(3);
	await expect.poll(distance).toBeLessThan(2);

	await scroll(false);
	await panel.getByRole('textbox', { name: 'Composer' }).fill('Another question');
	await panel.getByRole('button', { name: 'Send', exact: true }).click();
	await expect(transcript.getByText('Another question')).toBeInViewport();
	await append(5);
	await expect.poll(distance).toBeLessThan(2);

	async function scroll(bottom: boolean) {
		await transcript.evaluate((node, bottom) => new Promise<void>((resolve) => {
			node.addEventListener('scroll', () => resolve(), { once: true });
			node.scrollTop = bottom ? node.scrollHeight : node.scrollTop - 300;
		}), bottom);
	}

	await closeProject(page, name);
});

test('an evicted Chat ignores late items and restores its reading position', { tag: '@desktop' }, async ({ page }, { project, repeatEachIndex }) => {
	const items = Array.from({ length: 40 }, (_, index): Item[] => [
		{ kind: 'user', text: `Question ${index + 1}`, images: 0 },
		{ kind: 'text', text: 'A paragraph of conversation.\n\n'.repeat(60), streaming: false, phase: 'final' }
	]).flat();
	const ids: string[] = [];
	let detached = 0;
	let from = 0;
	let sendEarlier: (() => void) | undefined;
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data !== 'string') return socket.send(data);
			const message: ServerMessage = JSON.parse(data);
			if (message.type === 'chat.created') ids.push(message.chat.id);
			if (message.type !== 'chat.items' || message.chatId !== ids[0]) return socket.send(data);
			if (!detached) return socket.send(JSON.stringify({ ...message, items }));
			const start = Math.max(0, from - (from % 2) - 2);
			const outline = items.slice(0, start).flatMap((item, index) => (item.kind === 'user' ? [[index, item]] : []));
			setTimeout(() => socket.send(JSON.stringify({ ...message, start, outline, items: items.slice(start) })), 150);
		});
		socket.onMessage((data) => {
			const message: ClientMessage | undefined = typeof data === 'string' ? JSON.parse(data) : undefined;
			if (message?.type === 'chat.earlier' && message.chatId === ids[0]) {
				sendEarlier = () => socket.send(JSON.stringify({ type: 'chat.earlier', chatId: ids[0], start: 0, items: items.slice(0, message.before) }));
				return;
			}
			server.send(data);
			if (message?.type === 'chat.attach' && message.chatId === ids[0]) from = message.from;
			if (message?.type !== 'chat.detach' || message.chatId !== ids[0]) return;
			const item: Item = { kind: 'text', text: 'Late', streaming: false, phase: 'final' };
			socket.send(JSON.stringify({ type: 'chat.item', chatId: ids[0], index: items.length, item }));
			detached++;
		});
	});
	const name = `chat-evict-${project.name}-${repeatEachIndex}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`);
	await openProject(page, name);
	await newTab(page, 'Fake Claude');
	const transcript = page.locator('.panel[role="tabpanel"]:visible .transcript');
	const turn = (item: number) => transcript.locator(`[data-user-message="${item}"]`);
	const past = (item: number, target?: number) => turn(item).evaluate(async (node, target) => {
		const scroller = node.closest('.transcript')!;
		const measure = () => scroller.getBoundingClientRect().top - node.getBoundingClientRect().top;
		if (target !== undefined) scroller.scrollTop += target - measure();
		await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
		return Math.abs(measure() - 600);
	}, target);
	for (const [round, item] of [4, items.length - 2].entries()) {
		await expect(turn(0)).toBeAttached();
		await turn(item).scrollIntoViewIfNeeded();
		await expect.poll(() => turn(item).evaluate((node) => node.clientHeight)).toBeGreaterThan(1200);
		await expect.poll(() => past(item, 600)).toBeLessThan(2);
		for (const index of [1, 2]) {
			if (round) await showTab(page, ids[index]);
			else await newTab(page, 'Fake Claude');
			await expect.poll(() => ids.length).toBeGreaterThan(index);
			await expectShown(page, ids[index]);
		}
		await expect.poll(() => detached).toBe(round + 1);
		await showTab(page, ids[0]);
		await expect(turn(item)).toBeAttached();
		await expect(turn(0)).not.toBeAttached();
		await expect.poll(() => past(item)).toBeLessThan(2);
		await expect.poll(() => !!sendEarlier).toBe(true);
		sendEarlier!();
		sendEarlier = undefined;
		await expect(turn(0)).toBeAttached();
		await expect.poll(() => past(item)).toBeLessThan(2);
	}
	await closeProject(page, name);
});

test('the initial message stays below the navigator at the top of a chat', async ({ page }, { project }) => {
	const phone = project.name === 'pixel';
	let chatId: string;
	const items: Item[] = [
		{ kind: 'user', text: "On mobile, I'd like the swiping animation to be faster between e.g. projects and tabs. Also, can the order of screens follow the sidebar side setting?", images: 0 },
		{ kind: 'text', text: 'A paragraph of conversation.\n\n'.repeat(50), streaming: false, phase: 'final' }
	];
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data !== 'string') return socket.send(data);
			const message: ServerMessage = JSON.parse(data);
			if (message.type === 'chat.created') chatId = message.chat.id;
			socket.send(message.type === 'chat.items' && message.chatId === chatId ? JSON.stringify({ ...message, items }) : data);
		});
	});
	await openProject(page, 'alpha');
	await newTab(page, 'Fake Claude');
	const panel = page.getByRole('tabpanel').filter({ has: page.getByRole('textbox', { name: 'Composer' }) });
	const transcript = panel.locator('.transcript');
	const nav = page.getByRole('navigation', { name: 'User messages', exact: true });
	const hidden = () => phone ? expect(nav).toHaveCSS('opacity', '0') : expect(nav).toHaveCount(0);
	const message = panel.getByRole('region', { name: 'User message 1', exact: true });
	await expect(message).toBeAttached();
	await expect.poll(() => transcript.evaluate((node) => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThan(2);
	if (phone) {
		await expect(nav).toHaveCSS('opacity', '0');
		await transcript.evaluate((node) => { node.scrollTop = (node.scrollHeight - node.clientHeight) / 2; });
		await expect(nav).toHaveCSS('opacity', '1');
	}
	await transcript.evaluate((node) => { node.scrollTop = 0; });
	await hidden();
	const unobscured = () => expect.poll(() => message.evaluate((node) => {
		const port = node.closest('.transcript')!.getBoundingClientRect();
		const bounds = node.getBoundingClientRect();
		return bounds.top >= port.top && bounds.bottom <= port.bottom;
	})).toBe(true);
	await unobscured();
	if (phone) await expect(nav.getByRole('button', { name: 'Previous message', exact: true })).toBeDisabled();
	await openSettings(page, 'Appearance');
	const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
	await settings.getByRole('combobox', { name: 'UI font size', exact: true }).selectOption('22');
	await settings.getByRole('combobox', { name: 'Chat font size', exact: true }).selectOption('26');
	await settings.getByRole('button', { name: 'Close', exact: true }).click();
	await closeSheet(page);
	await hidden();
	await unobscured();
});
