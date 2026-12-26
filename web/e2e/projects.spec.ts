import { mkdirSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { openSettings } from './shell.ts';
import { expect, test, windowsHost } from './fixtures.ts';

test('the project picker focuses its input and opens a path chosen with arrow keys and Enter', { tag: '@desktop' }, async ({ page }) => {
	await page.goto('/');
	const open = page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name: 'Open Project' });
	await open.click();
	const dialog = page.getByRole('dialog');
	const input = dialog.getByRole('combobox');
	await expect(input).toBeFocused();
	await page.keyboard.type('beta');
	await expect(page.getByRole('option')).toHaveCount(1);
	await page.keyboard.press('Escape');
	await expect(dialog).toBeHidden();
	await open.click();
	await expect(input).toBeFocused();
	await expect(input).toHaveValue('');
	const paths = dialog.getByRole('option', { name: /[/\\](alpha|beta)$/ });
	await expect(paths).toHaveCount(2);
	await page.keyboard.press('ArrowDown');
	await expect(paths.nth(1)).toHaveAttribute('aria-selected', 'true');
	await page.keyboard.press('ArrowUp');
	await expect(paths.nth(0)).toHaveAttribute('aria-selected', 'true');
	await page.keyboard.press('ArrowDown');
	await page.keyboard.press('Enter');
	await expect(dialog).toBeHidden();
	await expect(page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name: 'beta', exact: true })).toHaveAttribute('aria-current', 'true');
});

test('with no Project open, the inline picker lists Project locations chosen from its empty state, and one click opens a folder', { tag: '@desktop' }, async ({ page }) => {
	await page.goto('/');
	const picker = page.getByRole('main').getByRole('option', { name: /[/\\]beta$/ });
	await expect(picker).toBeVisible();
	expect((await page.request.put('/api/project-locations', { data: [] })).ok()).toBe(true);
	if (windowsHost) {
		await expect(picker).toHaveCount(0);
		await openSettings(page, 'Projects');
	} else {
		await expect(page.getByRole('main').getByText('No Project locations')).toBeVisible();
		await page.getByRole('main').getByRole('button', { name: 'Choose Project locations' }).click();
	}
	const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
	await settings.getByRole('textbox', { name: 'Folder path' }).fill(join(process.env.STAMPEDE_E2E_ROOT!, 'projects'));
	await settings.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(settings.getByRole('region', { name: /[/\\]projects$/ })).toBeVisible();
	await settings.getByRole('button', { name: 'Close', exact: true }).click();
	await picker.click();
	await expect(page.getByRole('region', { name: 'beta', exact: true })).toBeVisible();
	await expect(page.getByRole('main').getByPlaceholder('Find a folder, or type a path')).toHaveCount(0);
});

test('go up from a Project location to create and open Projects in a sibling folder', { tag: '@desktop' }, async ({ page }) => {
	const parent = join(process.env.STAMPEDE_E2E_ROOT!, 'Writing');
	mkdirSync(join(parent, 'Drafts'), { recursive: true });
	await page.goto('/');
	const button = (name: string) => page.getByRole('button', { name, exact: true });
	await button('New folder').click();
	await button('Up one level').click();
	await button('Writing').click();
	const folder = page.getByRole('textbox', { name: 'Folder name' });
	await folder.fill('../Outside');
	await folder.press('Enter');
	await expect(page.getByRole('alert')).toContainText('single folder name');
	await folder.fill('Drafts');
	await folder.press('Enter');
	await expect(page.getByRole('alert')).toContainText('already exists');
	await folder.fill('Final copy');
	await button('Create and open').click();
	await expect(page.getByRole('region', { name: 'Final copy', exact: true })).toBeVisible();
	expect(statSync(join(parent, 'Final copy')).isDirectory()).toBe(true);

	await button('Open Project').click();
	await button('Up one level').click();
	await button('Browse Writing').click();
	await button('Browse Final copy').click();
	await button('Back').click();
	await button('Browse Drafts').click();
	await button('Open this folder').click();
	await expect(page.getByRole('region', { name: 'Drafts', exact: true })).toBeVisible();
});
