import { normalize } from 'node:path';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFileSync, mkdirSync, unlinkSync, writeFileSync } from 'node:fs';
import type { Page } from '@playwright/test';
import { expect, test } from './fixtures.ts';
import { closePinned, newTab, openProject, pinned, showSidebar } from './shell.ts';

const alpha = () => `${process.env.STAMPEDE_E2E_ROOT}/projects/alpha`;
const git = (dir: string, ...args: string[]) => execFileSync('git', ['-C', dir, ...args], { encoding: 'utf8' }).trimEnd();

for (const moveChanges of [true, false]) {
	test(`a Chat moves to a new worktree ${moveChanges ? 'with' : 'without'} the uncommitted changes and a note in its Composer`, { tag: '@desktop' }, async ({ page }, { project }) => {
		git(alpha(), 'config', 'user.name', 'stampede');
		git(alpha(), 'config', 'user.email', 'e2e@stampede.invalid');
		await openProject(page, 'alpha');
		await newTab(page, 'Fake Claude');
		const tab = await pinned(page.getByRole('tab', { name: /^Fake Claude/ }));
		const panel = page.getByRole('tabpanel').filter({ has: page.getByRole('textbox', { name: 'Composer' }) });
		const composer = panel.getByRole('textbox', { name: 'Composer' });
		await composer.fill('Say hello');
		await panel.getByRole('button', { name: 'Send', exact: true }).click();
		await expect(panel.getByText('Hello and', { exact: false })).toBeVisible();
		await expect(tab.getByTitle('done')).toBeVisible();
		writeFileSync(`${alpha()}/${project.name}.txt`, 'moved\n');
		writeFileSync(`${alpha()}/staged.txt`, 'staged\n');
		git(alpha(), 'add', 'staged.txt');
		writeFileSync(`${alpha()}/untracked.txt`, 'untracked\n');
		const changes = git(alpha(), 'status', '--porcelain');

		await panel.getByRole('button', { name: 'More', exact: true }).click();
		await page.getByRole('menuitem', { name: 'Move to new worktree…' }).click();
		const dialog = page.getByRole('dialog', { name: 'Move to new worktree' });
		const branch = dialog.getByRole('textbox', { name: 'New branch' });
		await expect(branch).toBeFocused();
		await expect.poll(() => dialog.evaluate((element) => {
			const rect = element.getBoundingClientRect();
			return rect.left >= 0 && rect.right <= innerWidth && rect.top >= 0 && rect.bottom <= innerHeight;
		})).toBe(true);
		await branch.fill('bad..name');
		await dialog.getByRole('button', { name: 'Move', exact: true }).click();
		await expect(dialog.getByRole('alert')).toHaveText('bad..name is not a valid branch name');
		const toggle = dialog.getByRole('switch', { name: 'Move uncommitted changes' });
		await expect(toggle).toBeChecked();
		if (!moveChanges) await toggle.click();
		await branch.fill('moved');
		await dialog.getByRole('button', { name: 'Move', exact: true }).click();
		await expect(dialog).toBeHidden();

		const worktree = git(alpha(), 'worktree', 'list', '--porcelain').split('\n').find((line) => line.startsWith('worktree ') && line.endsWith('/moved'))!.slice('worktree '.length);
		await expect(page.getByRole('tab', { name: 'Say hello' })).toHaveAttribute('aria-selected', 'true');
		await expect(composer).toHaveValue(new RegExp(`^FYI: Stampede moved this Chat to a new git worktree\\. The working directory is now \`${normalize(worktree).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\`, on the new branch \`moved\`, cut from \`main\` at \`\\w+\`${moveChanges ? ", and the uncommitted changes moved with it" : ""}\\.`));
		if (!moveChanges) await expect(composer).toHaveValue(/Any uncommitted changes were left in the original checkout/);
		expect(git(worktree, 'status', '--porcelain')).toBe(moveChanges ? changes : '');
		expect(git(alpha(), 'status', '--porcelain')).toBe(moveChanges ? '' : changes);
		const sidebar = await showSidebar(page);
		await expect(sidebar.getByRole('paragraph').filter({ has: page.getByRole('img', { name: 'Branch' }) })).toHaveText('moved');
	});
}

test.describe('Drawer Chat', () => {
	test.use({ edition: 'work' });

	test('moving to a Project focuses it with the moved Chat selected', { tag: '@desktop' }, async ({ page }) => {
		const name = 'beta';
		await openProject(page, name);
		await openProject(page, 'alpha');
		await page.keyboard.press('Control+Backquote');
		const drawer = page.getByRole('region', { name: 'Drawer' });
		await drawer.getByRole('button', { name: 'New Drawer Tab' }).click();
		await page.getByRole('menuitem', { name: 'Fake Claude', exact: true }).click();
		await drawer.getByRole('textbox', { name: 'Composer' }).fill('Review sources');
		await drawer.getByRole('button', { name: 'Send', exact: true }).click();
		await expect(drawer.getByText(/^Hello and welcome!/)).toBeVisible();
		await drawer.getByRole('button', { name: 'More', exact: true }).click();
		await expect(page.getByRole('menuitem', { name: 'Move to new worktree…' })).toHaveCount(0);
		await page.getByRole('menuitem', { name: 'Move to Project…' }).click();
		const dialog = page.getByRole('dialog', { name: 'Move to Project' });
		await dialog.getByRole('button', { name: /^beta / }).click();
		await dialog.getByRole('button', { name: 'Move', exact: true }).click();

		await expect(dialog).toBeHidden();
		await expect(page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name, exact: true })).toHaveAttribute('aria-current', 'true');
		await expect(page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab', { name: 'Review sources' })).toHaveAttribute('aria-selected', 'true');
		await expect(page.getByRole('textbox', { name: 'Composer' })).toHaveValue(/^FYI: Stampede moved this Chat from the Drawer/);
		await page.getByRole('button', { name: 'More', exact: true }).click();
		await expect(page.getByRole('menu')).toBeVisible();
		await expect(page.getByRole('menuitem', { name: 'Move to Project…' })).toHaveCount(0);
		await page.keyboard.press('Escape');
		await page.keyboard.press('Control+Backquote');
		await expect(drawer.getByRole('button', { name: 'New Drawer Tab' })).toBeVisible();
		await expect(drawer.getByRole('tab')).toHaveCount(0);
	});
});

test('only the Device focused on Main follows its checkout through a Split', { tag: '@desktop' }, async ({ page, browser, baseURL, request }) => {
	const root = process.env.STAMPEDE_E2E_ROOT!;
	appendFileSync(`${root}/config.toml`, '\n[[rig]]\nname = "Fake OpenCode"\nagent = "opencode"\nenv = { STAMPEDE_FAKE_FIXTURE = "move-mismatch" }\n');
	await expect.poll(async () => (await (await request.get('/api/rigs')).json()).some((rig: { name: string }) => rig.name === 'Fake OpenCode')).toBe(true);
	git(alpha(), 'worktree', 'add', '-q', '-b', 'outside', '../external');
	mkdirSync(`${root}/projects/external/inside`);
	await openProject(page, 'external');
	await openProject(page, 'alpha');
	await newTab(page, 'Fake OpenCode');
	const composer = page.getByRole('textbox', { name: 'Composer' });
	await composer.fill('Tour');
	await page.getByRole('button', { name: 'Send', exact: true }).click();
	const moving = await pinned(page.getByRole('tab', { name: 'Checkout tour' }));
	await composer.fill('Keep this draft');
	const other = await browser.newPage({ baseURL });
	await other.goto('/');
	const rail = other.getByRole('navigation', { name: 'Projects' });
	await rail.getByRole('button', { name: 'alpha', exact: true }).click();
	await rail.getByRole('button', { name: 'Expand project rail' }).click();
	await other.getByRole('tab', { name: 'Checkout tour' }).click();
	await newTab(other, 'Fake Claude');
	await expect(other.getByRole('tab', { name: /^Fake Claude/ })).toHaveAttribute('aria-selected', 'true');
	await other.keyboard.press('Control+;');
	await other.keyboard.press('s');
	await expect(other.getByRole('tablist', { name: 'Right Tabs' })).toBeVisible();
	const typing = other.getByRole('textbox', { name: 'Composer' }).last();
	await typing.fill('Do not disturb');
	writeFileSync(`${root}/opencode/enter`, '');
	const warning = page.getByRole('alert').filter({ hasText: 'Cannot verify Main’s checkout' });
	await expect(warning).toContainText('missing');
	await expect(warning).toContainText('Project actions are disabled');
	const steer = page.getByRole('button', { name: 'Steer', exact: true });
	await expect(steer).toBeDisabled();
	await expect(other.getByRole('alert').filter({ hasText: 'Cannot verify Main’s checkout' })).toBeVisible();
	writeFileSync(`${root}/opencode/recover`, '');
	await expect(warning).toBeHidden();
	await expect(steer).toBeEnabled();
	await expect(page.getByRole('button', { name: /^outside/ })).toHaveAttribute('aria-current', 'true');
	await expect(moving).toHaveAttribute('aria-selected', 'true');
	await expect(composer).toHaveValue('Keep this draft');
	await expect(page.getByText('No Snapshot in this Project for this turn.')).toBeVisible();
	await expect(other.getByText('Chat moved to outside')).toBeVisible();
	await expect(other.getByRole('tab', { name: 'Checkout tour' })).toHaveCount(0);
	await expect(rail.getByRole('button', { name: /Checkout tour/ })).toHaveCount(1);
	await expect(typing).toBeFocused();
	await page.context().setOffline(true);
	await expect(page.getByRole('status').filter({ hasText: 'Reconnecting…' })).toBeVisible();
	writeFileSync(`${root}/opencode/leave`, '');
	await expect(other.getByRole('tab', { name: 'Checkout tour' })).toHaveCount(1);
	await page.context().setOffline(false);
	await expect(page.getByText('Back home.')).toBeVisible();
	await expect(moving).toHaveAttribute('aria-selected', 'true');
	await expect(composer).toHaveValue('Keep this draft');
	await expect(page.getByRole('tablist', { name: 'Tabs', exact: true }).getByRole('tab').first()).toHaveAccessibleName('Checkout tour');
	await expect(typing).toBeFocused();
	await expect(typing).toHaveValue('Do not disturb');
	await other.close();
});

test('a Project assistant is one across worktrees and Devices, and its Thread keeps its checkout until the user chooses another', { tag: '@desktop' }, async ({ page, context }) => {
	git(alpha(), 'worktree', 'add', '-q', '-b', 'feature', '../feature');
	await openProject(page, 'feature');
	await openProject(page, 'alpha');
	const drawer = (device: Page) => device.getByRole('region', { name: 'Drawer' });
	const target = (device: Page) => drawer(device).getByRole('group', { name: 'Target' });
	const send = async (device: Page, text: string) => {
		await drawer(device).getByRole('textbox', { name: 'Composer' }).fill(text);
		await drawer(device).getByRole('button', { name: 'Send', exact: true }).click();
	};
	const rail = (device: Page, name: string) => device.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name, exact: true });

	await rail(page, 'alpha').click({ button: 'right' });
	await page.getByRole('menuitem', { name: 'Project assistant' }).click();
	await drawer(page).getByRole('button', { name: 'Fake Claude', exact: true }).click();
	await expect(target(page)).toContainText('Works in alpha');
	await send(page, 'Decide on tabs');
	await expect(drawer(page).getByText(/^Hello and welcome!/)).toBeVisible();

	const other = await context.newPage();
	await other.goto('/');
	await rail(other, 'feature').click();
	await newTab(other, 'Fake Claude');
	await newTab(other, 'Fake Codex');
	await expect(other.getByRole('tab', { name: /^Fake Codex/ })).toHaveAttribute('aria-selected', 'true');
	await other.keyboard.press('Control+;');
	await other.keyboard.press('s');
	await expect(other.getByRole('tablist', { name: 'Right Tabs' })).toBeVisible();
	await other.keyboard.press('Control+Backquote');
	await drawer(other).getByRole('radio', { name: 'Project' }).click();
	await expect(drawer(other).getByText('Decide on tabs', { exact: true })).toBeVisible();
	await expect(target(other)).toContainText('Works in alpha, while you’re in feature');
	await expect(target(page)).not.toContainText('while');
	await expect(other.getByRole('tab', { name: /^General/ })).toHaveCount(1);

	const ask = other.getByRole('dialog', { name: 'Continue in alpha?' });
	await other.getByRole('tab', { name: /^General/ }).click({ button: 'right' });
	await other.getByRole('menuitem', { name: 'New Session…' }).click();
	const session = other.getByRole('dialog', { name: 'New Session' });
	const handoff = session.getByRole('textbox', { name: 'Handoff' });
	await handoff.fill('Keep the same checkout');
	await session.getByRole('button', { name: 'Start Session' }).click();
	await ask.getByRole('button', { name: 'Cancel' }).click();
	await expect(handoff).toHaveValue('Keep the same checkout');
	await session.getByRole('button', { name: 'Cancel' }).click();

	await send(other, 'Carry on here');
	await ask.getByRole('button', { name: 'Cancel' }).click();
	await expect(drawer(other).getByRole('textbox', { name: 'Composer' })).toHaveValue('Carry on here');
	await expect(drawer(page).getByText('Carry on here', { exact: true })).toHaveCount(0);
	await drawer(other).getByRole('button', { name: 'Send', exact: true }).click();
	await ask.getByRole('button', { name: 'New Thread in feature' }).click();
	await other.getByRole('textbox', { name: 'Name' }).fill('Feature work');
	await other.getByRole('button', { name: 'Create' }).click();
	await expect(target(other)).toContainText('Works in feature');
	await expect(drawer(other).getByRole('region', { name: 'New Chat' })).toBeVisible();
	await expect(target(page)).toContainText('Works in alpha');

	git(alpha(), 'worktree', 'remove', '--force', '../feature');
	git(alpha(), 'worktree', 'add', '-q', '-b', 'impostor', '../feature');
	await send(other, 'Wait for me');
	await expect(target(other).getByRole('alert')).toContainText('so this Thread is paused');
	await expect(drawer(other).getByRole('list', { name: 'Queued' })).toContainText('Wait for me');
	await target(other).getByRole('button', { name: 'Choose target…' }).click();
	const choose = other.getByRole('dialog', { name: 'Choose target' });
	await choose.getByRole('combobox', { name: 'Checkout' }).selectOption({ label: 'alpha' });
	await choose.getByRole('button', { name: 'Use checkout' }).click();
	await expect(target(other)).toContainText('Works in alpha');
	await expect(drawer(other).getByText(/^Hello and welcome!/)).toBeVisible();
});

test('a Linked Chat and its Thread lead to each other as it works and after it reopens, without moving another Device', { tag: '@desktop' }, async ({ page, context, request }) => {
	const root = process.env.STAMPEDE_E2E_ROOT!;
	const session = 'linked-chat';
	const lines = (entries: object[]) => entries.map((entry) => JSON.stringify(entry)).join('\n');
	const begin = (id: string) => [
		{ stdin: { type: 'control_request', request_id: 'init', request: { subtype: 'initialize' } } },
		{ stdout: { type: 'control_response', response: { subtype: 'success', request_id: 'init', response: { models: [], commands: [] } } } },
		{ stdin: { type: 'user' } },
		{ stdout: { type: 'system', subtype: 'init', session_id: id } }
	];
	const says = (text: string) => [
		{ type: 'message_start', message: { id: 'reply' } },
		{ type: 'content_block_start', index: 0, content_block: { type: 'text', text } },
		{ type: 'content_block_stop', index: 0 }
	].map((event) => ({ stdout: { type: 'stream_event', event } }));
	const end = { stdout: { type: 'result', subtype: 'success' } };
	const gates = `${root}/linked`;
	mkdirSync(gates);
	const start = { action: 'start', project: createHash('sha256').update(normalize(alpha())).digest('hex').slice(0, 12), title: 'Fix the greeting', text: 'Say hello in greeting.ts.', rig: 'Fake Linked' };
	writeFileSync(`${gates}/home.jsonl`, lines([
		...begin('linking'),
		{ stdout: { type: 'assistant', message: { id: 'start', content: [{ type: 'tool_use', id: 'home', name: 'mcp__stampede_chat__linked_chats', input: start }] } } },
		{ home: start, tool: 'linked_chats' },
		end
	]));
	const kept = { sessionId: session, cwd: '/tmp/stampede-chat' };
	writeFileSync(`${gates}/linked.jsonl`, lines([
		...begin(session),
		{ gate: 'working' },
		...says('Greeting fixed.'),
		{ session: { ...kept, type: 'user', uuid: 'user', parentUuid: null, message: { role: 'user', content: start.text } } },
		{ session: { ...kept, type: 'assistant', uuid: 'assistant', parentUuid: 'user', message: { role: 'assistant', id: 'reply', content: [{ type: 'text', text: 'Greeting fixed.' }] } } },
		end
	]));
	for (const [name, fixture] of [['Fake Linker', 'home'], ['Fake Linked', 'linked']]) {
		appendFileSync(`${root}/config.toml`, `\n[[rig]]\nname = "${name}"\nagent = "claude-code"\nenv = { CLAUDE_CONFIG_DIR = '${root}/claude', STAMPEDE_FAKE_FIXTURE = '${gates}/${fixture}.jsonl', STAMPEDE_FAKE_GATES = '${gates}' }\n`);
	}
	await expect.poll(async () => (await (await request.get('/api/rigs')).json()).some((rig: { name: string }) => rig.name === 'Fake Linked')).toBe(true);

	await openProject(page, 'alpha');
	const other = await context.newPage();
	await other.goto('/');
	const rail = other.getByRole('navigation', { name: 'Projects' });
	await rail.getByRole('button', { name: 'alpha', exact: true }).click();
	await rail.getByRole('button', { name: 'Expand project rail' }).click();
	await newTab(other, 'Fake Claude');
	const typing = other.getByRole('textbox', { name: 'Composer' });
	await typing.fill('Do not disturb');
	await expect(typing).toBeFocused();

	const drawer = page.getByRole('region', { name: 'Drawer' });
	await page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name: 'Home', exact: true }).click();
	await drawer.getByRole('button', { name: 'Fake Linker', exact: true }).click();
	const composer = drawer.getByRole('textbox', { name: 'Composer' });
	await composer.fill('Get the greeting fixed');
	await drawer.getByRole('button', { name: 'Send', exact: true }).click();
	const card = drawer.getByRole('group', { name: start.title });
	await expect(card.getByRole('status')).toHaveText('Working');
	await expect(composer).toBeFocused();
	await expect(other.getByRole('tab', { name: /^Say hello in greeting/ })).toHaveAttribute('aria-selected', 'false');
	await expect(typing).toBeFocused();

	const tab = page.getByRole('tab', { name: /^Say hello in greeting/ });
	const panel = page.getByRole('tabpanel').filter({ has: page.getByRole('button', { name: 'Linked from Home · General' }) });
	await expect(tab).toHaveAttribute('aria-selected', 'false');
	await card.getByRole('button', { name: 'Go to Chat' }).click();
	await expect(tab).toHaveAttribute('aria-selected', 'true');
	unlinkSync(`${gates}/working`);
	await expect(panel.getByText('Greeting fixed.')).toBeVisible();
	await panel.getByRole('button', { name: 'Linked from Home · General' }).click();
	await expect(card.getByRole('status')).toHaveText('Turn ended');

	await page.keyboard.press('Control+Shift+Backquote');
	await closePinned(tab);
	await expect(tab).toHaveCount(0);
	await page.keyboard.press('Control+Shift+Backquote');
	await expect(card.getByRole('status')).toHaveText('Closed');
	await card.getByRole('button', { name: 'Reopen Chat' }).click();
	await expect(tab).toHaveAttribute('aria-selected', 'true');
	await expect(panel.getByText('Greeting fixed.')).toBeVisible();
	await panel.getByRole('button', { name: 'Linked from Home · General' }).click();
	await drawer.getByRole('button', { name: /^Linked Chats · 1/ }).click();
	await page.getByRole('menuitem', { name: start.title }).click();
	await expect(tab).toHaveAttribute('aria-selected', 'true');
	await expect(typing).toBeFocused();
	await expect(typing).toHaveValue('Do not disturb');
});
