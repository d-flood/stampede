import { expect, test } from './fixtures.ts';
import { writeFileSync } from 'node:fs';
import { showProjects } from './shell.ts';

// Reusing a worker must still give each test a fresh Host and data directory.
test.describe.configure({ mode: 'default' });

for (const name of ['first', 'second']) {
	test(`${name} test starts with fresh projects and data`, { tag: '@desktop' }, async ({ page }) => {
		writeFileSync(`${process.env.STAMPEDE_E2E_ROOT}/isolation.marker`, 'owned', { flag: 'wx' });
		await page.goto('/');
		const projects = await showProjects(page);
		const tiles = projects.getByRole('listitem', { includeHidden: true });
		await expect(tiles).toHaveCount(1);
		await expect(tiles.getByRole('button', { name: 'Home', exact: true })).toBeVisible();
		await projects.getByRole('button', { name: 'Open Project' }).click();
		await page.getByRole('option', { name: /[/\\]alpha$/ }).click();
		await expect(projects.getByRole('button', { name: 'alpha', exact: true })).toBeVisible();
	});
}
