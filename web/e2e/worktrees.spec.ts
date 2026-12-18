import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Chat, Project, ServerMessage } from '#lib/device.svelte.ts';
import { expect, test } from './fixtures.ts';
import type { Page, WebSocketRoute } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { expectSelected, newTab, openProject, pinned, showProjects, showSidebar } from './shell.ts';

const projectOf = (chat: Chat) => (chat.owner as { project: string }).project;

const alpha = () => join(process.env.STAMPEDE_E2E_ROOT!, 'projects', 'alpha');
const git = (...args: string[]) => execFileSync('git', ['-C', alpha(), ...args], { encoding: 'utf8' }).trim();

async function projectsScreen(page: Page) {
	await showProjects(page);
}

async function mint(page: Page, branch: string, from?: string) {
	await projectsScreen(page);
	await page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name: 'alpha', exact: true }).click({ button: 'right' });
	await page.getByRole('menuitem', { name: 'New worktree…' }).click();
	const dialog = page.getByRole('dialog', { name: 'New worktree' });
	const select = dialog.getByRole('combobox', { name: 'From' });
	await expect(select).toHaveValue('main');
	if (from) await select.selectOption(from);
	await dialog.getByRole('textbox', { name: 'New branch' }).fill(branch);
	await dialog.getByRole('button', { name: branch ? 'Create' : 'Open' }).click();
	await expect(dialog).toBeHidden();
}

test('a Project at a repository root mints worktrees from a chosen ref or an existing branch beside it until deleted', { tag: '@desktop' }, async ({ page }) => {
	git('update-ref', 'refs/remotes/origin/main', 'HEAD');
	git('branch', 'keep/me');
	await openProject(page, 'beta');
	await openProject(page, 'alpha');

	const rail = page.getByRole('navigation', { name: 'Projects' });
	await rail.getByRole('button', { name: 'beta', exact: true }).click({ button: 'right' });
	await expect(page.getByRole('menuitem', { name: 'Close' })).toBeVisible();
	await expect(page.getByRole('menuitem', { name: 'New worktree…' })).toHaveCount(0);
	await page.keyboard.press('Escape');

	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab');
	const count = await tabs.count();
	await newTab(page, 'Terminal');
	await expect(tabs).toHaveCount(count + 1);
	const chosen = await pinned(tabs.last());
	await newTab(page, 'Terminal');
	await expect(tabs).toHaveCount(count + 2);
	await chosen.click();

	await mint(page, 'try/it', 'origin/main');
	await newTab(page, 'Browser');
	await expect(page.getByRole('tabpanel', { name: 'Browser', exact: true })).toBeVisible();
	const worktrees = rail.getByRole('group', { name: 'Worktrees of alpha' });
	const tile = worktrees.getByRole('button', { name: 'try/it', exact: true });
	await expect(tile.locator('.tile')).toHaveText('It');
	await expect(tile).toHaveAttribute('aria-current', 'true');
	expect(git('rev-parse', 'try/it')).toBe(git('rev-parse', 'origin/main'));
	const branch = (await showSidebar(page)).getByRole('paragraph').filter({ has: page.getByRole('img', { name: 'Branch' }) });
	await expect(branch).toHaveText('try/it');

	await tile.click({ button: 'right' });
	await page.getByRole('menuitem', { name: 'Delete worktree' }).click();
	await expect(tile).toHaveCount(0);
	await expectSelected(chosen);
	await expect.poll(() => git('branch', '--list', 'try/it')).toBe('');

	await mint(page, '', 'keep/me');
	const kept = worktrees.getByRole('button', { name: 'keep/me', exact: true });
	await expect(kept).toHaveAttribute('aria-current', 'true');
	await showSidebar(page);
	await expect(branch).toHaveText('keep/me');

	const path = git('worktree', 'list', '--porcelain').split('\n').find((line) => line.startsWith('worktree ') && line.endsWith('/keep-me'))!.slice('worktree '.length);
	writeFileSync(join(path, '.gitignore'), '.env\n');
	const env = join(path, '.env');
	writeFileSync(env, 'secret');
	const remove = async () => {
		await kept.click({ button: 'right' });
		await page.getByRole('menuitem', { name: 'Delete worktree' }).click();
	};
	await remove();
	const warning = page.getByRole('dialog', { name: 'Delete worktree?' });
	await expect(warning).toContainText('1 ignored file');
	await expect(warning).toContainText('.env');
	await expect(warning).not.toContainText('secret');
	await warning.getByRole('button', { name: 'Cancel' }).click();
	await expect(warning).toBeHidden();
	expect(readFileSync(env, 'utf8')).toBe('secret');

	await remove();
	await expect(warning).toBeVisible();
	writeFileSync(env, 'edited');
	const confirm = warning.getByRole('button', { name: 'Delete', exact: true });
	await confirm.click();
	await expect(warning.getByRole('alert')).toContainText('worktree changed');
	expect(readFileSync(env, 'utf8')).toBe('edited');
	await confirm.click();
	await expect(kept).toHaveCount(0);
	expect(git('branch', '--list', 'keep/me')).toBe('keep/me');
});

test('worktrees are counted on their Project and listed under it, grouped in the collapsed rail only while it is active', async ({ page }, { project }) => {
	const phone = project.name === 'pixel';
	await openProject(page, 'beta');
	await openProject(page, 'alpha');
	await mint(page, 'one');
	await mint(page, 'two');
	await projectsScreen(page);

	const rail = page.getByRole('navigation', { name: 'Projects' });
	const row = rail.getByRole('listitem').filter({ has: page.getByRole('button', { name: 'alpha', exact: true }) });
	const square = row.getByRole('button', { name: 'alpha', exact: true });
	const worktrees = row.getByRole('group', { name: 'Worktrees of alpha' });
	await expect(row.locator('.count')).toHaveText('2');
	await expect(worktrees.locator('.tile')).toHaveText(['On', 'Tw']);
	const below = async () => {
		const [top, list] = [await square.boundingBox(), await worktrees.boundingBox()];
		return !!top && !!list && list.y >= top.y + top.height - 1;
	};
	await expect.poll(below).toBe(true);

	if (phone) return;

	await rail.getByRole('button', { name: 'beta', exact: true }).click();
	await expect(worktrees).toHaveCount(0);
	await expect(row.locator('.count')).toHaveText('2');
	await square.click();
	await expect(worktrees.getByRole('button')).toHaveCount(2);
	await rail.getByRole('button', { name: 'beta', exact: true }).click();

	const toggle = rail.getByRole('button', { name: 'Expand project rail' });
	await expect(toggle).toHaveAttribute('aria-expanded', 'false');
	await toggle.click();
	const list = page.getByRole('region', { name: 'Attention list' });
	await expect(list).toBeVisible();
	await expect(worktrees.getByRole('button')).toHaveCount(2);
	await rail.getByRole('button', { name: 'Collapse alpha', exact: true }).click();
	await expect(worktrees.getByRole('button')).toHaveCount(0);

	await page.reload();
	await expect(rail.getByRole('button', { name: 'Collapse project rail' })).toHaveAttribute('aria-expanded', 'true');
	await expect(list).toBeVisible();
	await expect(rail.getByRole('button', { name: 'Expand alpha', exact: true })).toHaveAttribute('aria-expanded', 'false');
	await expect(worktrees.getByRole('button')).toHaveCount(0);
});

test('a worktree reports Chat activity on its tile and parent, then transfers selection when listed', { tag: '@desktop' }, async ({ page }) => {
	let route: WebSocketRoute;
	let chat: Chat;
	let projects: Project[];
	await page.routeWebSocket('**/ws', (socket) => {
		route = socket;
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data === 'string') {
				const message: ServerMessage = JSON.parse(data);
				if (message.type === 'chat.created') chat = message.chat;
				if (message.type === 'projects.changed') projects = message.projects;
			}
			socket.send(data);
		});
	});
	await openProject(page, 'alpha');
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab');
	await newTab(page, 'Terminal');
	const terminal = await pinned(tabs.last());
	await newTab(page, 'Terminal');
	await expect(tabs).toHaveCount(2);
	await terminal.click();
	await mint(page, 'marks');
	await newTab(page, 'Fake Claude');
	const tab = await pinned(page.getByRole('tab', { name: /^Fake Claude/ }));
	await expect(tab.getByTitle('done')).toBeVisible();

	const rail = page.getByRole('navigation', { name: 'Projects' });
	const tile = rail.getByRole('group', { name: 'Worktrees of alpha' }).getByRole('button', { name: /^marks/ });
	const square = rail.getByRole('button', { name: 'alpha', exact: true });
	await expect(tile).toHaveAccessibleName('marks');
	route!.send(JSON.stringify({ type: 'chat.status', chatId: chat!.id, status: 'working' }));
	await expect(tab.getByTitle('working')).toBeVisible();
	await expect(square.getByTitle('working')).toBeVisible();
	await expect(tile.getByTitle('working')).toBeVisible();
	await expect(tile).toHaveAccessibleName('marks, working');
	route!.send(JSON.stringify({ type: 'chat.status', chatId: chat!.id, status: 'done' }));
	await expect(square.getByTitle('working')).toHaveCount(0);
	await expect(tile.getByTitle('working')).toHaveCount(0);
	route!.send(JSON.stringify({ type: 'chat.background', chatId: chat!.id, background: true }));
	await expect(tile.getByTitle('background')).toBeVisible();
	await expect(tile).toHaveAccessibleName('marks, background');
	route!.send(JSON.stringify({ type: 'chat.background', chatId: chat!.id, background: false }));
	await expect(tile.getByTitle('background')).toHaveCount(0);

	route!.send(JSON.stringify({ type: 'attention.changed', items: [{ projectId: projectOf(chat!), chatId: chat!.id, label: 'Fake Claude', status: 'waiting' }] }));
	await expect(tile.locator('.attention')).toHaveText('1');

	const { parent } = projects!.find(({ id }) => id === projectOf(chat!))!.worktree!;
	route!.send(JSON.stringify({ type: 'projects.changed', projects: projects!.filter(({ id }) => id !== projectOf(chat!)) }));
	await expect(tile).toHaveCount(0);
	await expectSelected(terminal);
	route!.send(JSON.stringify({ type: 'chats.changed', projectId: parent, chats: [{ ...chat!, owner: { project: parent } }] }));
	await expectSelected(tab);
});

test('a Launchpad lists Chats waiting in its worktrees and opens the chosen one', { tag: '@desktop' }, async ({ page }) => {
	let route: WebSocketRoute;
	let chat: Chat;
	await page.routeWebSocket('**/ws', (socket) => {
		route = socket;
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data === 'string') {
				const message: ServerMessage = JSON.parse(data);
				if (message.type === 'chat.created') chat = message.chat;
			}
			socket.send(data);
		});
	});
	await openProject(page, 'alpha');
	await mint(page, 'waits');
	await newTab(page, 'Fake Claude');
	const tab = await pinned(page.getByRole('tab', { name: /^Fake Claude/ }));
	await expect(tab.getByTitle('done')).toBeVisible();
	const rail = page.getByRole('navigation', { name: 'Projects' });
	await rail.getByRole('button', { name: 'alpha', exact: true }).click();
	const waiting = page.getByRole('region', { name: 'alpha', exact: true }).getByRole('region', { name: 'Waiting' });
	await expect(waiting).toHaveCount(0);
	route!.send(JSON.stringify({ type: 'attention.changed', items: [{ projectId: projectOf(chat!), chatId: chat!.id, label: 'Fake Claude', status: 'done' }] }));
	await waiting.getByRole('button', { name: /waits/ }).click();
	await expectSelected(tab);
	await expect(rail.getByRole('group', { name: 'Worktrees of alpha' }).getByRole('button', { name: /^waits/ })).toHaveAttribute('aria-current', 'true');
});

test('Windows Hosts hide deferred Cloud Hosts and language servers', { tag: ['@desktop', '@windows'] }, async ({ page }) => {
	await openProject(page, 'alpha');
	const rail = page.getByRole('navigation', { name: 'Projects' });
	await rail.getByRole('button', { name: 'alpha', exact: true }).click({ button: 'right' });
	await page.getByRole('menuitem', { name: 'New worktree…' }).click();
	const dialog = page.getByRole('dialog', { name: 'New worktree' });
	await expect(dialog).toBeVisible();
	await expect(dialog.getByRole('radio', { name: 'Cloud Host' })).toHaveCount(0);
	await page.keyboard.press('Escape');
	await expect(dialog).toBeHidden();
	await (await showSidebar(page)).getByRole('button', { name: 'greeting.ts', exact: true }).click();
	await expect(page.locator('.editor:not([hidden]) .cm-content')).toContainText('greeting');
	await expect(page.getByRole('switch', { name: 'Language server' })).toHaveCount(0);
});
