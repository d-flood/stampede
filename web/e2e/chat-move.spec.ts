import { normalize } from 'node:path';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { expect, test } from './fixtures.ts';
import { newTab, openProject, pinned, showSidebar } from './shell.ts';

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
