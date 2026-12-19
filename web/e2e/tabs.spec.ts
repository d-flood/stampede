import { expect, test } from './fixtures.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { closeProject, closeTab, expectCurrent, newTab, openProject, openSettings, pinned, showSidebar } from './shell.ts';

async function chooseNewTab(page: Page, label: string) {
	await page.keyboard.press('Control+T');
	const picker = page.getByRole('dialog', { name: 'New Tab', exact: true });
	const query = picker.getByRole('combobox');
	await expect(query).toBeFocused();
	await query.fill(label);
	await page.keyboard.press('Enter');
	await expect(picker).toBeHidden();
}

test('active tabs expose a close button and preserve unsaved edits', async ({ page }, { project }) => {
	await openProject(page, 'alpha');
	const sidebar = await showSidebar(page);
	if (project.name === 'pixel') {
		await expect(page.getByRole('separator', { name: 'Resize sidebar' })).toHaveCount(0);
		await expect.poll(async () => {
			const box = await sidebar.boundingBox();
			return box && Math.round(box.x + box.width);
		}).toBe(page.viewportSize()!.width);
	}
	const file = `${project.name}.txt`;
	await sidebar.getByRole('button', { name: file, exact: true }).click();
	if (project.name === 'pixel') await expect(sidebar).toBeHidden();
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true });
	const close = tabs.getByRole('button', { name: `Close ${file}`, exact: true });
	await expect(close).toBeVisible();
	await expect.poll(async () => {
		const box = await close.boundingBox();
		return box && box.width >= 24 && box.height >= 24;
	}).toBe(true);
	const editor = page.locator('.editor:not([hidden]) .cm-content');
	await editor.click();
	await page.keyboard.type('unsaved');
	if (project.name === 'pixel') {
		const portrait = page.viewportSize()!;
		await page.setViewportSize({ width: portrait.height, height: portrait.width });
		await editor.click();
		await expect(editor).toContainText('unsaved');
		await page.setViewportSize(portrait);
		await expect(editor).toContainText('unsaved');
	}
	await close.click();
	const dialog = page.getByRole('dialog', { name: 'Discard unsaved changes?' });
	await expect(dialog).toBeVisible();
	await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
	await expectCurrent(page, file);
	await editor.click();
	await page.keyboard.press('Control+W');
	await dialog.getByRole('button', { name: 'Discard', exact: true }).click();
	await expect(tabs.getByRole('tab', { name: file })).toHaveCount(0);
});

test('terminal and drawer tabs close directly on desktop and tablet', async ({ page }, { project }) => {
	if (project.name === 'pixel') await page.setViewportSize({ width: 1024, height: 768 });
	await page.goto('/');
	await page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name: 'Open Project' }).click();
	await page.getByRole('option', { name: /[/\\]beta$/ }).click();
	await expect(page.getByRole('dialog')).toBeHidden();
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true });
	for (let i = 0; i < 2; i++) {
		await newTab(page, 'Terminal');
		await expect(tabs.getByRole('tab')).toHaveCount(i + 1);
		await expect(tabs.getByRole('tab').last()).toHaveAttribute('aria-selected', 'true');
	}
	await expect(tabs.getByRole('button', { name: /^Close / })).toHaveCount(1);
	const close = tabs.getByRole('button', { name: /^Close / });
	await expect.poll(async () => {
		const box = await close.boundingBox();
		return box && box.width >= (project.name === 'pixel' ? 48 : 24) && box.height >= (project.name === 'pixel' ? 48 : 24);
	}).toBe(true);
	if (project.name === 'pixel') await close.tap();
	else await close.click();
	await expect(tabs.getByRole('tab')).toHaveCount(1);
	await expect(tabs.getByRole('tab')).toHaveAttribute('aria-selected', 'true');
	await close.click();
	await expect(tabs.getByRole('tab')).toHaveCount(0);
	await page.keyboard.press('Control+Backquote');
	const drawer = page.getByRole('region', { name: 'Drawer' });
	await expect.poll(() => drawer.evaluate((element) => getComputedStyle(element).transform)).toBe('none');
	await drawer.getByRole('button', { name: 'New Drawer Tab' }).click();
	await page.getByRole('menuitem', { name: 'Terminal', exact: true }).click();
	await expect(drawer.getByRole('tab')).toHaveCount(1);
	const closeDrawerTab = drawer.getByRole('button', { name: /^Close / });
	if (project.name === 'pixel') await closeDrawerTab.tap();
	else await closeDrawerTab.click();
	await expect(drawer.getByRole('tab')).toHaveCount(0);
});

test('Tab shortcuts target the focused area and ignore held keys', { tag: '@desktop' }, async ({ page }) => {
	await openProject(page, 'alpha');
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab');
	const count = await tabs.count();
	await chooseNewTab(page, 'Terminal');
	await expect(tabs).toHaveCount(count + 1);
	await expect(tabs.last()).toHaveAttribute('aria-selected', 'true');
	await expect(page.locator('.terminal:visible [contenteditable="true"]')).toBeFocused();
	const first = await tabs.last().getAttribute('data-tab');
	await page.keyboard.down('Control');
	await page.keyboard.down('Shift');
	await page.keyboard.down('t');
	await expect(tabs).toHaveCount(count + 2);
	await page.keyboard.down('t');
	await page.keyboard.up('t');
	await page.keyboard.up('Shift');
	await page.keyboard.up('Control');
	await expect(tabs).toHaveCount(count + 2);
	await expect(tabs.last()).toHaveAttribute('aria-selected', 'true');
	await expect(page.locator('.terminal:visible [contenteditable="true"]')).toBeFocused();
	await page.keyboard.press('Control+W');
	await expect(tabs).toHaveCount(count + 1);
	await expect(page.locator(`[data-tab="${first}"]`)).toHaveAttribute('aria-selected', 'true');
	await expect(page.locator('.terminal:visible [contenteditable="true"]')).toBeFocused();
	await page.keyboard.press('Control+Backquote');
	const drawer = page.getByRole('region', { name: 'Drawer' });
	await expect.poll(() => drawer.evaluate((element) => getComputedStyle(element).transform)).toBe('none');
	for (let i = 1; i <= 2; i++) {
		if (i === 1) await page.keyboard.press('Control+Shift+T');
		else await chooseNewTab(page, 'Terminal');
		await expect(drawer.getByRole('tab')).toHaveCount(i);
		await expect(drawer.getByRole('tab').last()).toHaveAttribute('aria-selected', 'true');
		await expect(drawer.locator('.terminal:visible [contenteditable="true"]')).toBeFocused();
	}
	for (let i = 1; i >= 0; i--) {
		await page.keyboard.press('Control+W');
		await expect(drawer.getByRole('tab')).toHaveCount(i);
	}
	await page.keyboard.press('Control+W');
	await expect(tabs).toHaveCount(count + 1);
	await page.keyboard.press('Control+Backquote');
	await expect(drawer).toHaveAttribute('inert', '');
	await page.keyboard.press('Control+W');
	await expect(tabs).toHaveCount(count);
});

test('Drawer keeps focus while a Project Terminal initializes',{ tag: '@desktop' }, async ({ page }) => {
	await openProject(page, 'beta');
	await page.evaluate(() => {
		const load = document.fonts.load.bind(document.fonts);
		document.fonts.load = (...args) => new Promise<FontFace[]>((resolve, reject) => {
			document.addEventListener('release-terminal-font', () => {
				document.fonts.load = load;
				load(...args).then(resolve, reject);
			}, { once: true });
		});
	});
	await page.keyboard.press('Control+Shift+T');
	await expect(page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab')).toHaveCount(1);
	await page.keyboard.press('Control+Backquote');
	const drawer = page.getByRole('region', { name: 'Drawer' });
	await expect.poll(() => drawer.evaluate((element) => getComputedStyle(element).transform)).toBe('none');
	await page.evaluate(() => document.dispatchEvent(new Event('release-terminal-font')));
	await expect(page.getByRole('main').locator('.terminal canvas')).toBeVisible();
	await expect(drawer.getByRole('button', { name: 'Fake Claude', exact: true })).toBeFocused();
	await page.keyboard.press('Control+Shift+T');
	await expect(drawer.getByRole('tab')).toHaveCount(1);
	await expect(drawer.locator('.terminal:visible [contenteditable="true"]')).toBeFocused();
});

test('created tabs activate before the tab list broadcast arrives', { tag: '@desktop' }, async ({ page }) => {
	let delaying = false;
	let created = '';
	const held: (() => void)[] = [];
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		server.onMessage((message) => {
			if (typeof message === 'string') {
				const data = JSON.parse(message);
				if (data.type === 'terminal.created') created = data.terminal.id;
				if (data.type === 'chat.created') created = data.chat.id;
				if (delaying && ['terminals.changed', 'chats.changed'].includes(data.type)) {
					held.push(() => socket.send(message));
					return;
				}
			}
			socket.send(message);
		});
	});
	const folder = 'tab-race';
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${folder}`, { recursive: true });
	await openProject(page, folder);
	for (const label of ['Terminal', 'Fake Claude']) {
		delaying = true;
		created = '';
		await newTab(page, label);
		await expect.poll(() => created).not.toBe('');
		const tab = page.locator(`[data-tab="${created}"]`);
		await expect(tab).toHaveAttribute('aria-selected', 'true');
		await expect(page.getByRole('menu')).toBeHidden();
		delaying = false;
		for (const release of held.splice(0)) release();
		await expect(tab).toHaveAttribute('aria-selected', 'true');
	}
	await closeProject(page, folder);
});

test('the Open File shortcut and New Tab picker focus the selected content', { tag: '@desktop' }, async ({ page, context }) => {
	await context.grantPermissions(['clipboard-read', 'clipboard-write']);
	const folder = 'tab-picker';
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${folder}`, { recursive: true });
	await openProject(page, folder);
	await expect(page.getByRole('region', { name: folder, exact: true }).getByRole('button', { name: 'Open file', exact: true })).toContainText('Ctrl ⇧ O');
	await page.keyboard.press('Control+Shift+O');
	const files = page.getByRole('dialog', { name: 'Open File', exact: true });
	await expect(files.getByRole('combobox')).toBeFocused();
	await page.keyboard.press('Escape');
	await expect(files).toBeHidden();

	await newTab(page, 'Terminal');
	const terminal = page.locator('.terminal:visible [contenteditable="true"]');
	await expect(terminal).toBeVisible();
	await page.getByRole('button', { name: 'New Tab', exact: true }).click();
	const labels = await page.getByRole('menu').locator('.label').allTextContents();
	await page.keyboard.press('Escape');
	await terminal.focus();
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab');
	const count = await tabs.count();
	await page.keyboard.press('Control+T');
	const picker = page.getByRole('dialog', { name: 'New Tab', exact: true });
	await expect(picker.getByRole('option')).toHaveCount(labels.length);
	expect(await picker.locator('.item .label').allTextContents()).toEqual(labels);
	await page.keyboard.press('Control+W');
	await page.keyboard.press('Control+Shift+T');
	await page.keyboard.press('Control+Shift+1');
	await expect(picker).toBeVisible();
	await expect(tabs).toHaveCount(count);
	await page.keyboard.press('Escape');
	await expect(picker).toBeHidden();
	await expect(terminal).toBeFocused();
	await chooseNewTab(page, 'Browser');
	await expect(tabs.last()).toHaveAttribute('aria-selected', 'true');
	const address = page.getByRole('textbox', { name: 'Host address', exact: true });
	await expect(address).toBeFocused();
	await address.fill('normal copy');
	await page.keyboard.press('Control+A');
	await page.keyboard.press('Control+C');
	await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('normal copy');
	await page.keyboard.press('Control+W');
	await expect(tabs).toHaveCount(count);
	await expect(terminal).toBeFocused();
	await chooseNewTab(page, 'Fake Claude');
	const chat = page.getByRole('tab', { name: /^Fake Claude$/ });
	await expect(chat).toHaveAttribute('aria-selected', 'true');
	await expect(page.getByRole('textbox', { name: 'Composer', exact: true })).toBeFocused();
	await expect(chat.getByTitle('done')).toBeVisible();
	await page.keyboard.press('Control+W');
	await expect(chat).toHaveCount(0);
	await chooseNewTab(page, 'Open file');
	await expect(files.getByRole('combobox')).toBeFocused();
	await expect(files.getByRole('combobox')).toHaveValue('');
	await page.keyboard.press('Escape');
	await closeProject(page, folder);
});

test('History focuses an Open Chat on its existing Split side', { tag: '@desktop' }, async ({ page }) => {
	const folder = 'chats-list';
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${folder}`, { recursive: true });
	writeFileSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${folder}/draft.txt`, 'draft');
	await openProject(page, folder);
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab');
	const opened = [];
	for (const [index, item] of ['Fake Claude', 'Terminal', 'Fake Codex'].entries()) {
		await newTab(page, item);
		await expect(tabs).toHaveCount(index + 1);
		opened.push(await pinned(page.getByRole('tab', { selected: true })));
	}
	const [chat, terminal, other] = opened;
	await page.keyboard.press('Control+;');
	await page.keyboard.press('s');
	await expect(page.getByRole('tablist', { name: 'Right Tabs' }).getByRole('tab')).toHaveCount(1);
	await terminal.click();
	await other.click();
	await expect(chat).toHaveAttribute('aria-selected', 'false');
	await page.getByRole('button', { name: 'History', exact: true }).click();
	const list = page.getByRole('dialog', { name: 'History' });
	const query = list.getByRole('combobox', { name: 'Find a Chat or session' });
	await expect(query).toBeFocused();
	await expect(list.getByRole('option', { name: /Fake Claude/ })).toHaveCount(0);
	await query.fill('Fake Claude');
	const match = list.getByRole('option', { name: /Fake Claude.*Open/ });
	await match.hover();
	await expect(chat.locator('..')).toHaveAttribute('data-linked', '');
	await expect(chat).toHaveAttribute('aria-selected', 'false');
	await match.click();
	await expect(page.getByRole('tablist', { name: /^(Left|Right) Tabs$/ }).getByRole('tab')).toHaveCount(3);
	await expect(list).toBeHidden();
	await expect(page.getByRole('tablist', { name: 'Left Tabs' }).locator(`[data-tab="${await chat.getAttribute('data-tab')}"]`)).toHaveAttribute('aria-selected', 'true');
	await expect(page.getByRole('textbox', { name: 'Composer' }).first()).toBeFocused();

	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'draft.txt', exact: true }).click();
	const editor = page.locator('.editor:not([hidden]) .cm-content');
	await editor.click();
	await page.keyboard.type('unsaved');
	const composer = page.getByRole('textbox', { name: 'Composer', exact: true });
	await composer.fill('Still writing');
	const settings = await openSettings(page, 'Appearance');
	const placement = (name: string, value: string) => settings.getByRole('radiogroup', { name }).getByRole('radio', { name: value }).click();
	await placement('Chat tabs', 'Project rail');
	await placement('Other tabs', 'Project rail');
	await settings.getByRole('button', { name: 'Close', exact: true }).click();
	await page.getByRole('button', { name: 'Expand project rail' }).click();
	const rail = page.getByRole('list', { name: `Tabs in ${folder}` });
	const draft = rail.getByRole('button', { name: 'draft.txt Unsaved changes', exact: true });
	await expect(page.locator('main .strip')).toHaveCount(0);
	await expect(rail.getByRole('listitem').filter({ hasText: /Right\s*Focused/ })).toBeVisible();
	await newTab(page, 'Fake Claude');
	await expect(composer).toHaveValue('');
	await page.keyboard.press('Control+;');
	await page.keyboard.press('4');
	await expect(composer).toHaveValue('Still writing');
	await openSettings(page, 'Appearance');
	await placement('Other tabs', 'Top');
	await settings.getByRole('button', { name: 'Close', exact: true }).click();
	await expect(editor).toContainText('unsaved');
	await expect(composer).toHaveValue('Still writing');
	await expect(page.getByRole('tablist', { name: 'Right Tabs' })).toHaveCount(0);
	const left = page.getByRole('tablist', { name: 'Left Tabs' });
	await expect(left.getByRole('tab', { name: 'draft.txt', selected: true })).toBeVisible();
	await expect.poll(() => composer.evaluate((node) => node.closest('.view')!.clientHeight)).toBe(await page.locator('main').evaluate((node) => node.clientHeight));
	await page.keyboard.press('Control+;');
	await page.keyboard.press('1');
	await expect(left.getByRole('tab', { selected: true })).toHaveCount(0);
	await left.getByRole('tab', { name: 'draft.txt' }).click();
	await expect(editor).toContainText('unsaved');
	await openSettings(page, 'Appearance');
	await placement('Chat tabs', 'Both');
	await placement('Other tabs', 'Both');
	await settings.getByRole('button', { name: 'Close', exact: true }).click();
	await draft.dragTo(page.getByRole('tablist', { name: 'Right Tabs' }));
	await expect(page.getByRole('tablist', { name: 'Right Tabs' }).getByRole('tab', { name: 'draft.txt' })).toHaveAttribute('aria-selected', 'true');
	await expect(rail.locator('[aria-current=true]')).toHaveCount(2);
	await expect(rail.getByRole('listitem').filter({ hasText: /Right\s*Focused/ })).toBeVisible();
	await page.keyboard.press('Control+;');
	await page.keyboard.press('1');
	await expect(rail.getByRole('listitem').filter({ hasText: /Left\s*Focused/ })).toBeVisible();
	await draft.click();
	await expect(editor).toContainText('unsaved');
	await draft.press('F2');
	const rename = page.getByRole('dialog', { name: 'Rename File' });
	await rename.getByRole('textbox').fill('notes.txt');
	await rename.getByRole('button', { name: 'Rename' }).click();
	const notes = rail.getByRole('button', { name: 'notes.txt Unsaved changes', exact: true });
	await notes.click({ button: 'right' });
	await page.getByRole('menuitem', { name: 'Close' }).click();
	const discard = page.getByRole('dialog', { name: 'Discard unsaved changes?' });
	await discard.getByRole('button', { name: 'Cancel' }).click();
	await expect(editor).toContainText('unsaved');
	await notes.hover();
	await rail.getByRole('button', { name: 'Close notes.txt' }).click();
	await discard.getByRole('button', { name: 'Discard', exact: true }).click();
	await expect(notes).toHaveCount(0);
	await closeProject(page, folder);
});

test('Chat Tabs lead the strip behind a separator, and the order survives a reload', { tag: '@desktop' }, async ({ page }) => {
	const folder = 'tab-groups';
	mkdirSync(`${process.env.STAMPEDE_E2E_ROOT}/projects/${folder}`, { recursive: true });
	await openProject(page, folder);
	const strip = page.getByRole('tablist', { name: 'Tabs', exact: true });
	const tabs = strip.getByRole('tab');
	const opened: string[] = [];
	for (const [index, item] of ['Terminal', 'Fake Claude', 'Fake Claude'].entries()) {
		await newTab(page, item);
		await expect(tabs).toHaveCount(index + 1);
		opened.push((await page.getByRole('tab', { selected: true }).getAttribute('data-tab'))!);
		await expect(strip.locator('.separator')).toHaveCount(index ? 1 : 0);
	}
	const [terminal, chat, other] = opened;
	const grouped = [chat, other, terminal];
	const shown = () => tabs.evaluateAll((all) => all.map((tab) => tab.getAttribute('data-tab')));
	await expect.poll(shown).toEqual(grouped);
	await expect.poll(() => page.evaluate(async () => {
		const layout = await (await fetch(`/api/devices/${sessionStorage.getItem('deviceId')}/layout`)).json();
		return Object.values(layout?.projects ?? {}).flatMap((project) => (project as { tabs: { id?: string }[] }).tabs.map((tab) => tab.id));
	})).toEqual(grouped);
	await page.reload();
	await expect.poll(shown).toEqual(grouped);
	await expect(strip.locator('.separator')).toHaveCount(1);
	await page.keyboard.press('Control+;');
	await page.keyboard.press('1');
	const composer = page.getByRole('textbox', { name: 'Composer', exact: true });
	await composer.fill('Hello');
	await composer.press('Enter');
	await expect(page.getByText(/^Hello and welcome!/)).toBeVisible();
	expect(await shown()).toEqual(grouped);
	await page.keyboard.press('Control+;');
	await page.keyboard.press('2');
	await expect(page.locator(`[data-tab="${other}"]`)).toHaveAttribute('aria-selected', 'true');
	await closeProject(page, folder);
});

test('long filenames and comparison targets share a narrow Split without covering controls', { tag: '@desktop' }, async ({ page }) => {
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/alpha`;
	const file = 'customer-notifications-and-delivery-preferences.integration.ts';
	const target = 'release/customer-notifications-and-delivery-preferences-before-migration';
	const git = (...args: string[]) => execFileSync('git', ['-C', root, '-c', 'user.name=stampede', '-c', 'user.email=e2e@stampede.invalid', '-c', 'commit.gpgsign=false', ...args]);
	git('branch', target);
	git('switch', '-qc', 'feature');
	writeFileSync(`${root}/${file}`, 'export const active = true;\n');
	git('add', file);
	git('commit', '-qm', 'Add preferences');

	await page.setViewportSize({ width: 1080, height: 760 });
	await openProject(page, 'alpha');
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'desktop.txt', exact: true }).click();
	await expect(page.getByRole('tab', { name: 'desktop.txt', selected: true })).toBeVisible();
	await sidebar.getByRole('button', { name: file, exact: true }).click();
	await expect(page.getByRole('tab', { name: file, selected: true })).toBeVisible();
	await page.keyboard.press('Control+;');
	await page.keyboard.press('s');
	const right = page.getByRole('tablist', { name: 'Right Tabs' });
	const editor = right.getByRole('tab', { name: file, exact: true });
	await expect(editor).toBeVisible();
	await sidebar.getByRole('radio', { name: 'Compare', exact: true }).click();
	await sidebar.getByRole('button', { name: /^Target/ }).click();
	await page.getByRole('option', { name: target, exact: true }).click();
	await sidebar.getByRole('list', { name: 'Compared files' }).getByRole('button', { name: file, exact: true }).click();
	const diff = right.getByRole('tab', { selected: true });
	await expect(diff).toContainText(target);
	const close = right.getByRole('button', { name: `Close ${file}` });
	await expect(close).toBeInViewport({ ratio: 1 });
	expect(await right.evaluate((list) => list.scrollLeft)).toBeGreaterThan(0);
	for (const label of [editor.locator('.label'), diff.locator('.label'), diff.locator('.vs')]) {
		expect(await label.evaluate((node) => node.clientWidth > 0 && node.scrollWidth > node.clientWidth && getComputedStyle(node).textOverflow === 'ellipsis')).toBe(true);
	}
	await diff.hover();
	const tip = page.getByRole('tooltip');
	await expect(tip).toContainText(file);
	await expect(tip).toContainText(target);
	await close.click();
	await expect(editor).toHaveAttribute('aria-selected', 'true');
	await expect(close).toBeInViewport({ ratio: 1 });
});
