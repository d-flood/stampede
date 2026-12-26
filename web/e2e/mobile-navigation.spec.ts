import { expect, test } from './fixtures.ts';
import type { Locator, Page } from '@playwright/test';
import type { ServerMessage } from '#lib/device.svelte.ts';
import { closeSheet, expectCurrent, longPress, newTab, openProject, showProjects, showSidebar, touchSwipe } from './shell.ts';

async function swipeAcross(page: Page, distance: number) {
	const box = (await page.locator('.phone .page').boundingBox())!;
	await touchSwipe(page, box.x + box.width / 2, box.y + box.height / 3, distance);
}

async function liftAway(tab: Locator) {
	const box = (await tab.boundingBox())!;
	await touchSwipe(tab.page(), box.x + box.width / 2, box.y + box.height / 2, -150, true);
}

function typing(page: Page) {
	return page.evaluate(() => !!document.activeElement?.matches('input, textarea, [contenteditable="true"]'));
}

test('phone swipes open Projects and the Sidebar over the Tab, and back or a choice closes them', { tag: '@phone' }, async ({ page, context, baseURL }) => {
	let report = 'Report';
	let revise!: (heading: string) => void;
	await context.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data !== 'string') return socket.send(data);
			const message: ServerMessage = JSON.parse(data);
			if (message.type !== 'chat.items') return socket.send(data);
			revise = (heading) => {
				report = heading;
				socket.send(JSON.stringify({ ...message, items: [{ kind: 'html', title: 'Report', html: `<h1>${heading}</h1>` }] }));
			};
			revise(report);
		});
	});
	await openProject(page, 'alpha');
	const projects = page.getByRole('navigation', { name: 'Projects' });
	const sidebar = page.getByRole('complementary', { name: 'Sidebar' });

	await swipeAcross(page, 180);
	await expect(projects).toBeVisible();
	await closeSheet(page);
	await page.goBack();
	await expect(projects).toBeVisible();
	await closeSheet(page);

	await swipeAcross(page, -180);
	await expect(sidebar).toBeVisible();
	await page.goBack();
	await expect(sidebar).toBeHidden();
	await swipeAcross(page, -180);
	await sidebar.getByRole('button', { name: 'greeting.ts', exact: true }).click();
	await expect(sidebar).toBeHidden();
	await expectCurrent(page, 'greeting.ts');

	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true });
	const greeting = tabs.getByRole('tab', { name: 'greeting.ts', exact: true });
	for (const [origin, distance] of [[greeting, 180], [tabs, -180]] as const) {
		const box = (await origin.boundingBox())!;
		await touchSwipe(page, box.x + box.width / 2, box.y + box.height / 2, distance);
		await expect(projects).toBeHidden();
		await expect(sidebar).toBeHidden();
		await expect(greeting).toHaveAttribute('aria-selected', 'true');
	}

	for (const name of ['README.md', 'desktop.txt', 'pixel.txt']) {
		await (await showSidebar(page)).getByRole('button', { name, exact: true }).click();
		await expectCurrent(page, name);
	}
	const offset = () => tabs.evaluate((element) => element.scrollLeft);
	await expect.poll(offset).toBeGreaterThan(0);
	const box = (await tabs.boundingBox())!;
	const y = box.y + box.height / 2;
	await touchSwipe(page, box.x + box.width / 3, y, 220);
	await expect.poll(offset).toBe(0);
	await touchSwipe(page, box.x + box.width / 3, y, 220);
	await expectCurrent(page, 'pixel.txt');
	await expect(projects).toBeHidden();
	await touchSwipe(page, box.x + box.width * 0.8, y, -220);
	await expect.poll(offset).toBeGreaterThan(0);
	await expect(sidebar).toBeHidden();

	await newTab(page, 'Fake Claude');
	const chat = page.getByRole('tab', { name: /^Fake Claude/ });
	await expect(chat).toHaveAttribute('aria-selected', 'true');
	const chatId = (await chat.getAttribute('data-tab'))!;
	await newTab(page, 'Terminal');
	const projectId = (await (await showProjects(page)).locator('[data-project]').first().getAttribute('data-project'))!;
	await closeSheet(page);
	await page.close();

	const fresh = await context.newPage();
	await fresh.goto('data:text/html,Outside');
	await fresh.goto(baseURL!);
	const home = fresh.getByRole('region', { name: 'Projects', exact: true });
	const row = home.locator(`[data-row="${chatId}"] button.item`);
	await expect(home.getByRole('region', { name: 'Attention list' })).toBeVisible();
	await expect(row).toBeVisible();
	const peek = fresh.getByRole('dialog', { name: 'Peek' });
	await longPress(row, () => expect(peek).toBeVisible());
	await fresh.goBack();
	await expect(peek).toHaveCount(0);
	await expect(home).toBeVisible();
	for (let visit = 0; visit < 10; visit++) {
		await row.click();
		await expect(home).toBeHidden();
		await expect(fresh.locator(`[data-tab="${chatId}"]`)).toHaveAttribute('aria-selected', 'true');
		const frame = fresh.frameLocator('iframe[title="Report"]');
		await expect(frame.getByRole('heading', { name: report })).toBeVisible();
		if (visit === 1) {
			revise('Updated report');
			await expect(frame.getByRole('heading', { name: report })).toBeVisible();
		}
		if (visit === 0) {
			await fresh.reload();
			await expect(home).toBeHidden();
			await expect(fresh.locator(`[data-tab="${chatId}"]`)).toHaveAttribute('aria-selected', 'true');
		}
		if (visit === 2) {
			await frame.locator('html').evaluate(() => history.pushState({}, ''));
			await fresh.getByRole('button', { name: 'Projects', exact: true }).click();
		} else await fresh.goBack();
		await expect(home).toBeVisible();
	}
	await fresh.goBack();
	await expect(fresh).toHaveURL('data:text/html,Outside');
	await fresh.close();

	const notified = await context.newPage();
	await notified.goto(`${baseURL}/?project=${encodeURIComponent(projectId)}&tab=${encodeURIComponent(chatId)}`);
	const notificationHome = notified.getByRole('region', { name: 'Projects', exact: true });
	await expect(notified.locator(`[data-tab="${chatId}"]`)).toHaveAttribute('aria-selected', 'true');
	await expect(notificationHome).toBeHidden();
	await notified.goBack();
	await expect(notificationHome.getByRole('region', { name: 'Attention list' })).toBeVisible();
	await notified.close();
});

test('phone Tab strip switches without the keyboard and closes Tabs dragged up unless they ask first', { tag: '@phone' }, async ({ page }) => {
	await openProject(page, 'alpha');
	await newTab(page, 'Fake Claude');
	await newTab(page, 'Terminal');
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true });
	expect((await tabs.boundingBox())!.y).toBeGreaterThan(page.viewportSize()!.height * 0.8);

	const chat = tabs.getByRole('tab', { name: /^Fake Claude/ });
	await chat.click();
	await expect(chat).toHaveAttribute('aria-selected', 'true');
	await expect(page.getByRole('textbox', { name: 'Composer' })).toBeVisible();
	expect(await typing(page)).toBe(false);
	const terminal = tabs.getByRole('tab').last();
	await terminal.click();
	await expect(terminal).toHaveAttribute('aria-selected', 'true');
	expect(await typing(page)).toBe(false);

	await liftAway(terminal);
	await expect(tabs.getByRole('tab')).toHaveCount(1);

	await (await showSidebar(page)).getByRole('button', { name: 'greeting.ts', exact: true }).click();
	await page.locator('.editor:not([hidden]) .cm-content').click();
	await page.keyboard.type('unsaved');
	const file = tabs.getByRole('tab', { name: 'greeting.ts' });
	await liftAway(file);
	const confirm = page.getByRole('dialog', { name: 'Discard unsaved changes?' });
	await confirm.getByRole('button', { name: 'Cancel', exact: true }).click();
	await expect(file).toBeVisible();
	expect((await file.boundingBox())!.y).toBeGreaterThanOrEqual((await tabs.boundingBox())!.y - 1);
});

test('two Devices share one Home and each returns to its own Thread, apart from the Drawer', { tag: '@phone' }, async ({ page, context }) => {
	test.slow();
	const other = await context.newPage();
	const devices = [page, other];
	const drawer = (device: Page) => device.getByRole('region', { name: 'Drawer' });
	const send = async (device: Page, text: string) => {
		await drawer(device).getByRole('textbox', { name: 'Composer' }).fill(text);
		await drawer(device).getByRole('button', { name: 'Send', exact: true }).click();
		await expect(drawer(device).getByText(/^Hello and welcome!/)).toBeVisible();
	};
	const openHome = async (device: Page) => {
		await showProjects(device);
		await device.getByRole('region', { name: 'Projects' }).getByRole('button', { name: 'Home', exact: true }).click();
	};
	await openProject(page, 'alpha');
	await other.goto('/');
	for (const device of devices) {
		await openHome(device);
		await expect(drawer(device).getByText(/^Everyone with access to this Host/)).toBeVisible();
	}
	await drawer(other).getByRole('button', { name: 'Fake Claude', exact: true }).click();
	for (const device of devices) await expect(drawer(device).getByRole('tab')).toHaveText(['General']);

	await drawer(page).getByRole('button', { name: 'New Thread' }).click();
	await page.getByRole('textbox', { name: 'Name' }).fill('Taxes');
	await page.getByRole('button', { name: 'Create' }).click();
	await expect(drawer(page).getByRole('tab', { selected: true })).toHaveText('Taxes');
	await expect(drawer(other).getByRole('tab')).toHaveCount(2);
	await send(page, 'Find my receipts');
	await send(other, 'Plan my week');

	await drawer(page).getByRole('radio', { name: 'Drawer' }).click();
	await drawer(page).getByRole('button', { name: 'Fake Claude', exact: true }).click();
	await send(page, 'One quick question');

	let notification: URLSearchParams | undefined;
	other.on('websocket', (socket) => socket.on('framereceived', ({ payload }) => {
		if (typeof payload !== 'string') return;
		const message: ServerMessage = JSON.parse(payload);
		if (message.type !== 'hello') return;
		const home = message.assistants?.find((assistant) => !assistant.project);
		const tab = home?.threads.find((thread) => thread.title === 'Taxes')?.chatId;
		if (home && tab) notification = new URLSearchParams({ project: 'assistant:' + home.id, tab });
	}));
	for (const [device, title, said] of [[page, 'Taxes', 'Find my receipts'], [other, 'General', 'Plan my week']] as const) {
		await device.reload();
		await openHome(device);
		await expect(drawer(device).getByRole('tab', { selected: true })).toHaveText(title);
		await expect(drawer(device).getByText(said, { exact: true })).toBeVisible();
	}
	await drawer(page).getByRole('button', { name: 'Close Drawer' }).click();
	await showProjects(page);
	await page.getByRole('button', { name: 'Drawer', exact: true }).click();
	await expect(drawer(page).getByRole('tab')).toHaveCount(1);
	await expect(drawer(page).getByText('One quick question', { exact: true })).toBeVisible();

	await other.goto('/?' + notification);
	await expect(drawer(other).getByRole('tab', { selected: true })).toHaveText('Taxes');
	await expect(drawer(other).getByText('Find my receipts', { exact: true })).toBeVisible();
});

test('the rail and the Drawer open the same Project assistant, without a Tab', { tag: '@phone' }, async ({ page }) => {
	await openProject(page, 'alpha');
	const drawer = page.getByRole('region', { name: 'Drawer' });
	const item = page.getByRole('menuitem', { name: 'Project assistant' });
	await longPress((await showProjects(page)).getByRole('button', { name: 'alpha', exact: true }), async () => { await expect(item).toBeVisible(); });
	await item.click();
	await drawer.getByRole('button', { name: 'Fake Claude', exact: true }).click();
	await expect(drawer.getByRole('group', { name: 'Target' })).toContainText('Works in alpha');
	await drawer.getByRole('button', { name: 'New Thread' }).click();
	await page.getByRole('textbox', { name: 'Name' }).fill('Release');
	await page.getByRole('button', { name: 'Create' }).click();
	await expect(drawer.getByRole('tab', { selected: true })).toHaveText('Release');
	await drawer.getByRole('button', { name: 'Close Drawer' }).click();

	await showProjects(page);
	await page.getByRole('button', { name: 'Drawer', exact: true }).click();
	await drawer.getByRole('radio', { name: 'Project' }).click();
	await expect(drawer.getByRole('tab', { selected: true })).toHaveText('Release');
	await drawer.getByRole('button', { name: 'Close Drawer' }).click();
	await expect(page.getByRole('tab')).toHaveCount(0);
});
