import type { ServerMessage } from '#lib/device.svelte.ts';
import { expect, test } from './fixtures.ts';
import type { Locator, Page, WebSocketRoute } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';
import { softwareRendering } from './gpu.ts';
import { newTab, openProject, screen, showSidebar } from './shell.ts';

declare global {
	interface Window {
		clicked?: number;
		measured?: number;
		loaded?: { id: string; count: number; received: number; painted: number; latest?: string | null };
		received?: number;
		shown?: Promise<number>;
	}
}

test.skip(softwareRendering, 'Paint budgets measure hardware GPU rendering');

const runs = 5;
const files = ['one.ts', 'two.ts', 'three.ts', 'four.ts', 'five.ts'];

function fixture(name: string) {
	const dir = `${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`;
	mkdirSync(dir, { recursive: true });
	const step = (n: number) => `export function step${n}(input: number): number {\n\treturn input * ${n} + ${n};\n}\n`;
	const source = Array.from({ length: 50 }, (_, n) => step(n)).join('\n');
	for (const file of files) writeFileSync(`${dir}/${file}`, source);
	return name;
}

function longSession(session: string, turns: number) {
	const entries: object[] = [];
	const uuid = (index: number) => `${session.slice(0, 8)}-0000-4000-8000-${String(index).padStart(12, '0')}`;
	const push = (role: 'user' | 'assistant', content: unknown) =>
		entries.push({ type: role, uuid: uuid(entries.length), parentUuid: entries.length ? uuid(entries.length - 1) : null, sessionId: session, message: { role, content } });
	const code = (seed: number) => Array.from({ length: 12 }, (_, n) => `const value${n} = compute(${n}, ${seed});`).join('\n');
	for (let turn = 0; turn < turns; turn++) {
		push('user', `Turn ${turn}: handle case ${turn} in the \`parser\`.`);
		push('assistant', [{ type: 'tool_use', id: `read-${turn}`, name: 'Read', input: { file_path: `/project/parser${turn % 5}.ts` } }]);
		push('user', [{ type: 'tool_result', tool_use_id: `read-${turn}`, content: code(turn) }]);
		push('assistant', [{ type: 'tool_use', id: `test-${turn}`, name: 'Bash', input: { command: 'pnpm test parser' } }]);
		push('user', [{ type: 'tool_result', tool_use_id: `test-${turn}`, content: ' ✓ parser\n ✓ lexer' }]);
		push('assistant', [{ type: 'text', text: `## Case ${turn}\n\nHandled **case ${turn}** in \`parse()\`.\n\n- Kept the API\n- Added tests\n\n\`\`\`ts\n${code(turn)}\n\`\`\`` }]);
	}
	return entries.map((entry) => JSON.stringify(entry)).join('\n');
}

function mark(page: Page, name: string, after = 0) {
	return page.evaluate(
		([name, after]) =>
			new Promise<number>((resolve) => {
				new PerformanceObserver((list, observer) => {
					const mark = list.getEntriesByName(name).find((mark) => mark.startTime > after);
					if (!mark) return;
					observer.disconnect();
					resolve(mark.startTime);
				}).observe({ type: 'mark', buffered: true });
			}),
		[name, after] as const
	);
}

async function newTerminal(page: Page) {
	const tabs = page.getByRole('tablist', { name: 'Tabs' }).getByRole('tab');
	const count = await tabs.count();
	await newTab(page, 'Terminal');
	await expect(tabs).toHaveCount(count + 1);
	const id = (await tabs.last().getAttribute('data-tab'))!;
	await mark(page, `painted:${id}`);
	await expect.poll(() => screen(page), { timeout: 15_000 }).toMatch(/\S/);
	return id;
}

async function startClick(page: Page, target: Locator) {
	await page.evaluate(() =>
		addEventListener('click', ({ timeStamp }) => (window.clicked = timeStamp), { capture: true, once: true })
	);
	await target.click();
	return page.evaluate(() => window.clicked!);
}

async function measure(page: Page, target: Locator, tab: Locator) {
	const clicked = await startClick(page, target);
	const id = await tab.getAttribute('data-tab');
	return (await mark(page, `painted:${id}`, clicked)) - clicked;
}

function check(name: string, times: number[], budget: number) {
	const median = times.toSorted((a, b) => a - b)[Math.floor(times.length / 2)];
	console.log(`${test.info().project.name} ${name}: median ${median.toFixed(1)} ms of ${times.map((time) => time.toFixed(1))}`);
	expect.soft(median, `${name} median`).toBeLessThanOrEqual(budget);
}

async function untilShown(page: Page, target: Locator, selector: string) {
	await page.evaluate((selector) => {
		window.shown = new Promise((resolve) => {
			const observer = new MutationObserver(() => {
				if (!document.querySelector(selector)) return;
				observer.disconnect();
				requestAnimationFrame(() => setTimeout(() => resolve(performance.now())));
			});
			observer.observe(document.body, { subtree: true, childList: true, attributeFilter: ['class'] });
		});
	}, selector);
	const clicked = await startClick(page, target);
	return (await page.evaluate(() => window.shown!)) - clicked;
}

test('Files, new Tabs and first send in a large Project', async ({ page }, { project }) => {
	const name = fixture(`large-${project.name}`);
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`;
	const dirs = Array.from({ length: runs }, (_, index) => `src-${index}`);
	for (const dir of dirs) {
		mkdirSync(`${root}/${dir}`);
		for (let i = 0; i < 300; i++) writeFileSync(`${root}/${dir}/file-${i}.ts`, `export const value = "${dir}-${i}";`);
	}
	await page.goto('/');
	await page.getByRole('button', { name: 'Open Project' }).click();
	const entry = page.getByRole('option').filter({ hasText: name });
	check('Project to File tree', [await untilShown(page, entry, '.tree [title="src-0"]')], 300);
	const sidebar = await showSidebar(page);
	const times = [];
	for (const dir of dirs) {
		times.push(await untilShown(page, sidebar.locator(`[title="${dir}"]`), `.tree [title="${dir}/file-0.ts"]`));
	}
	check('Expand directory', times, 150);
	const toggle = page.getByRole('button', { name: 'Sidebar', exact: true });
	await toggle.click();
	check('Reopen Files', [await untilShown(page, toggle, `aside:not(.closed) .tree [title="${dirs.at(-1)}"]`)], 200);

	const menu = page.getByRole('button', { name: 'New Tab' });
	for (const [item, kind] of [['Terminal', 'terminal'], ['Fake Claude', 'agent']]) {
		await menu.click();
		const trigger = page.getByRole('menuitem', { name: item, exact: true });
		check(`New ${item}`, [await measure(page, trigger, page.locator(`[data-tab].${kind}`))], 500);
	}
	await page.getByRole('textbox', { name: 'Composer' }).fill('Greet the reader');
	check('First send to user message', [await untilShown(page, page.getByRole('button', { name: 'Send', exact: true }), '.panel:not([hidden]) .user')], 500);
	await expect(page.locator('.panel:visible .block > .text')).toContainText('welcome');
});

test('switching Tab or Project paints within 50 ms, and opening a file within 100 ms', async ({ page }, { project }) => {
	const [one, two] = [fixture(`perf-${project.name}-one`), fixture(`perf-${project.name}-two`)];
	await openProject(page, two);
	const other = await newTerminal(page);
	await openProject(page, one);
	const terminals = [await newTerminal(page), await newTerminal(page)];
	const tab = (id: string) => page.locator(`[data-tab="${id}"]`);

	const tabSwitches = [];
	for (let run = 0; run < runs; run++) {
		const id = terminals[run % 2];
		tabSwitches.push(await measure(page, tab(id), tab(id)));
	}
	check('Tab switch', tabSwitches, 50);

	const projectSwitches = [];
	for (let run = 0; run < runs; run++) {
		const [name, id] = run % 2 ? [one, terminals[0]] : [two, other];
		const entry = page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name, exact: true });
		projectSwitches.push(await measure(page, entry, tab(id)));
	}
	check('Project switch', projectSwitches, 50);

	const opens = [];
	for (const file of files) {
		const sidebar = await showSidebar(page);
		// Find the Tab by CSS: a role query computes accessible names on the main thread being timed.
		opens.push(await measure(page, sidebar.getByRole('button', { name: file, exact: true }), page.locator('[role="tab"]', { hasText: file })));
	}
	check('Open file', opens, 100);
});

test('a long Chat paints within 300 ms of loading, switches back within 150 ms, and shows a new item within 80 ms', async ({ page }, { project }) => {
	let route: WebSocketRoute;
	await page.routeWebSocket('**/ws', (socket) => {
		route = socket;
		const server = socket.connectToServer();
		server.onMessage((data) => socket.send(data));
	});
	await page.addInitScript(() => {
		const Native = WebSocket;
		window.WebSocket = class extends Native {
			constructor(...args: ConstructorParameters<typeof WebSocket>) {
				super(...args);
				this.addEventListener('message', ({ data }) => {
					if (typeof data !== 'string') return;
					if (data.startsWith('{"type":"chat.item"')) window.received = performance.now();
					if (!data.startsWith('{"type":"chat.items"')) return;
					const at = performance.now();
					new PerformanceObserver((list, observer) => {
						const { chatId, start, items } = JSON.parse(data);
						const painted = list.getEntriesByName(`painted:${chatId}`)[0];
						if (!painted) return;
						observer.disconnect();
						const panel = document.querySelector('.panel:not([hidden]) .transcript');
						const reply = panel?.querySelector('.turn:last-child .block:last-child > .text');
						const view = panel?.getBoundingClientRect();
						const box = reply?.getBoundingClientRect();
						const latest = view && box && box.top < view.bottom && box.bottom > view.top ? reply?.textContent : null;
						window.loaded = { id: chatId, count: start + items.length, received: at, painted: painted.startTime, latest };
					}).observe({ type: 'mark' });
				});
			}
		};
	});
	const name = `long-chat-${project.name}`;
	const path = `${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`;
	const sessions = `${process.env.STAMPEDE_E2E_ROOT}/claude/projects/${path.replace(/[^a-zA-Z0-9]/g, '-')}`;
	const session = '5e5510b0-1111-4111-8111-111111111111';
	mkdirSync(path, { recursive: true });
	mkdirSync(sessions, { recursive: true });
	writeFileSync(`${sessions}/${session}.jsonl`, longSession(session, 500));
	await openProject(page, name);
	const terminal = page.locator(`[data-tab="${await newTerminal(page)}"]`);
	await page.getByRole('button', { name: 'History', exact: true }).click();
	const opened = await startClick(page, page.getByRole('dialog', { name: 'History' }).getByRole('option').filter({ hasText: 'Turn 0:' }));
	const id = (await page.getByRole('tab', { name: /^Turn 0:/ }).getAttribute('data-tab'))!;
	const chat = page.locator(`[data-tab="${id}"]`);
	async function latestReply() {
		await page.waitForFunction((id) => window.loaded?.id === id, id);
		const loaded = (await page.evaluate(() => window.loaded))!;
		expect(loaded.latest).toContain('Handled case 499');
		return loaded;
	}
	const first = await latestReply();
	check('Open Session to latest reply', [first.painted - opened], 900);
	check('Long Chat paint', [first.painted - first.received], 300);

	await page.reload();
	const restored = await latestReply();
	check('Reload to latest reply', [restored.painted], 900);
	await terminal.click();
	await page.reload();
	await mark(page, `painted:${await terminal.getAttribute('data-tab')}`);
	const clicked = await startClick(page, chat);
	const loaded = await latestReply();
	expect(loaded.received).toBeGreaterThanOrEqual(clicked);
	check('Open long Chat after reload', [loaded.painted - clicked], 300);
	await expect(page.locator('.panel:not([hidden]) [data-user-message]')).toHaveCount(500, { timeout: 30_000 });

	const switches = [];
	for (let run = 0; run < runs; run++) {
		await terminal.click();
		switches.push(await measure(page, chat, chat));
	}
	check('Long Chat switch', switches, 150);

	await page.emulateMedia({ reducedMotion: 'no-preference' });
	const transcript = page.locator('.panel:not([hidden]) .transcript');
	const jump = page.locator('.panel:not([hidden]) button[aria-label="Jump to latest"]');
	const jumps = [];
	for (let run = 0; run < runs; run++) {
		await transcript.evaluate((node) => { node.scrollTop = 0; });
		await expect(jump).toBeVisible();
		await transcript.evaluate((node) => {
			window.shown = new Promise((resolve) => {
				node.addEventListener('scrollend', () => {
					requestAnimationFrame(() => setTimeout(() => resolve(performance.now())));
				}, { once: true });
			});
		});
		const start = await startClick(page, jump);
		jumps.push((await page.evaluate(() => window.shown!)) - start);
		await expect(jump).toBeHidden();
		expect(await transcript.evaluate((node) => node.scrollHeight - node.clientHeight - node.scrollTop)).toBeLessThan(2);
	}
	check('Jump to latest', jumps, 100);
	await expect(transcript.locator('.turn:last-child .block:last-child > .text')).toBeInViewport();
	await page.emulateMedia({ reducedMotion: 'reduce' });

	const count = loaded.count;
	const additions = [];
	for (let run = 0; run < runs; run++) {
		const text = `New item ${run}`;
		await page.evaluate((text) => {
			const panel = document.querySelector('.panel:not([hidden])')!;
			window.shown = new Promise((resolve) => {
				const observer = new MutationObserver(() => {
					if (!panel.querySelector('.turn:last-child')?.textContent?.includes(text)) return;
					observer.disconnect();
					requestAnimationFrame(() => setTimeout(() => resolve(performance.now() - window.received!)));
				});
				observer.observe(panel, { subtree: true, childList: true, characterData: true });
			});
		}, text);
		route!.send(JSON.stringify({ type: 'chat.item', chatId: id, index: count + run, item: { kind: 'text', text, streaming: false, phase: 'commentary' } }));
		additions.push(await page.evaluate(() => window.shown!));
	}
	check('Long Chat new item', additions, 80);
});

test('a working Chat moves its marks without layout, and its streamed text leaves the Project rail alone', async ({ page }, { project }) => {
	let route: WebSocketRoute;
	const chatIds: string[] = [];
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data === 'string') {
				const message: ServerMessage = JSON.parse(data);
				if (message.type === 'chat.created') { route = socket; chatIds.push(message.chat.id); }
			}
			socket.send(data);
		});
	});
	const name = `working-${project.name}`;
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`);
	await openProject(page, name);
	for (const created of [1, 2]) {
		await newTab(page, 'Fake Claude');
		await expect.poll(() => chatIds.length).toBe(created);
	}
	const rail = page.getByRole('navigation', { name: 'Projects' });
	await rail.getByRole('button', { name: 'Expand project rail' }).click();
	await expect(rail.locator('[data-row]')).toHaveCount(2);
	await page.emulateMedia({ reducedMotion: 'no-preference' });
	const send = (message: ServerMessage) => route.send(JSON.stringify(message));
	const [done, chatId] = chatIds;
	send({ type: 'chat.items', chatId: done, items: [] });
	send({ type: 'chat.item', chatId, index: 0, item: { kind: 'text', text: 'Start', streaming: true, phase: 'final' } });
	for (const id of chatIds) send({ type: 'chat.status', chatId: id, status: 'working' });
	await expect(rail.locator('[data-row] [title="working"]')).toHaveCount(2);
	const cdp = await page.context().newCDPSession(page);
	await cdp.send('Performance.enable');
	const layouts = async () => (await cdp.send('Performance.getMetrics')).metrics.find(({ name }) => name === 'LayoutCount')!.value;
	await page.waitForTimeout(1000);
	const before = await layouts();
	await page.waitForTimeout(1000);
	const moved = (await layouts()) - before;
	console.log(`${project.name} working marks: ${moved} layouts in 1 s`);
	expect(moved).toBeLessThan(10);

	send({ type: 'chat.status', chatId: done, status: 'done' });
	await expect(rail.locator('[data-row] [title="working"]')).toHaveCount(1);
	await page.waitForTimeout(500);
	await page.evaluate(() => {
		const measure = Element.prototype.getBoundingClientRect;
		window.measured = 0;
		Element.prototype.getBoundingClientRect = function () {
			if (this.matches('[data-row], [data-flip]')) window.measured!++;
			return measure.call(this);
		};
	});
	for (let index = 0; index < 20; index++) send({ type: 'chat.append', chatId, index: 0, text: ` word${index}` });
	await expect(page.locator('.panel:visible .text')).toContainText('word19');
	expect(await page.evaluate(() => window.measured)).toBe(0);
});

for (const streaming of [true, false]) {
	test(`closing a Chat releases cached ${streaming ? 'streaming' : 'completed'} reply versions`, async ({ page }, { project }) => {
		let route: WebSocketRoute;
		let chatId: string;
		await page.routeWebSocket('**/ws', (socket) => {
			const server = socket.connectToServer();
			server.onMessage((data) => {
				if (typeof data !== 'string') return socket.send(data);
				const message: ServerMessage = JSON.parse(data);
				if (message.type === 'chat.created') { route = socket; chatId = message.chat.id; }
				socket.send(data);
			});
		});
		const name = `chat-memory-${project.name}`;
		mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`);
		await openProject(page, name);
		await page.getByRole('button', { name: 'New Tab' }).click();
		await page.getByRole('menuitem', { name: 'Fake Claude', exact: true }).click();
		await expect(page.getByRole('region', { name: 'New Chat' })).toBeVisible();
		const cdp = await page.context().newCDPSession(page);
		const heap = async () => {
			await cdp.send('HeapProfiler.collectGarbage');
			return (await cdp.send('Runtime.getHeapUsage')).usedSize;
		};
		const before = await heap();
		const text = 'A paragraph with **formatting** and `code`.\n\n'.repeat(1000);
		route!.send(JSON.stringify({ type: 'chat.item', chatId: chatId!, index: 0, item: { kind: 'text', text, streaming, phase: 'commentary' } }));
		const reply = page.locator('.panel:visible .text');
		await expect(reply.locator('p')).toHaveCount(1000);
		for (let index = 0; index < 100; index++) {
			const delta = ` Snapshot ${index}.`;
			route!.send(JSON.stringify({ type: 'chat.append', chatId: chatId!, index: 0, text: delta }));
			await expect.poll(() => reply.evaluate((node, suffix) => node.textContent!.trimEnd().endsWith(suffix), delta.trimStart()), { intervals: [10] }).toBe(true);
		}
		await page.getByRole('button', { name: 'Close Fake Claude', exact: true }).click();
		await expect(page.getByRole('tab', { name: 'Fake Claude', exact: true })).toHaveCount(0);
		await expect(page.locator('.panel .text')).toHaveCount(0);
		const after = await heap();
		console.log(`${project.name} ${streaming ? 'streaming' : 'completed'} Chat retained ${(after - before) / 2**20} MiB after closing`);
		expect(after - before).toBeLessThan(8 << 20);
	});
}
