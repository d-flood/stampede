import type { Reading, ResetCredits, ServerMessage } from '#lib/device.svelte.ts';
import { expect, test } from './fixtures.ts';
import { openProject, showProjects } from './shell.ts';

test('redeeming a Codex reset from the popover updates the Usage row', async ({ page }, { project }) => {
	const now = Date.now();
	const day = 86_400_000;
	let credits: ResetCredits | null = { availableCount: 2, expiresAt: now + 2 * day, creditId: 'next' };
	let readings: Reading[] = [{ agent: 'codex', window: 'five-hour', used: 1, readAt: now }];
	let update = () => {};
	const attempts: { idempotencyKey: string; creditId?: string }[] = [];
	await page.clock.install({ time: now });
	await page.emulateMedia({ reducedMotion: 'reduce' });
	await page.routeWebSocket('**/ws', (socket) => {
		update = () => socket.send(JSON.stringify({ type: 'usage.changed', readings, codexResets: credits } satisfies ServerMessage));
		const server = socket.connectToServer();
		server.onMessage((data) => {
			if (typeof data === 'string' && JSON.parse(data).type === 'usage.changed') update();
			else socket.send(data);
		});
	});
	await page.route('**/api/usage/codex/reset', async (route) => {
		attempts.push(route.request().postDataJSON());
		credits = { availableCount: 1, expiresAt: now + 17 * day, creditId: 'later' };
		readings = [{ ...readings[0], used: 0 }];
		update();
		await route.fulfill({ json: 'reset' });
	});
	let usage = page.getByRole('region', { name: 'Usage windows' });
	if (project.name === 'pixel') {
		await page.goto('/');
		await showProjects(page);
	} else {
		await openProject(page, 'alpha');
		const sidebar = page.getByRole('complementary', { name: 'Sidebar' });
		await expect(sidebar).toBeVisible();
		usage = sidebar.getByRole('region', { name: 'Usage windows' });
	}
	const codex = usage.getByRole('group', { name: 'Codex', exact: true });
	await expect(codex).toHaveText('5h 100 2 resets');
	await expect.poll(() => usage.locator('.row').evaluate((node) => node.scrollWidth <= node.clientWidth && node.scrollHeight <= node.clientHeight)).toBe(true);
	await usage.getByRole('button', { name: 'Usage details' }).click();
	const details = page.getByRole('dialog', { name: 'Usage details' });
	const row = details.locator('.resets');
	await expect(row).toContainText('2 resets');
	await expect(row.locator('time')).toHaveText('Expires in 2d');
	await row.getByRole('button', { name: 'Use a reset' }).click();
	await expect(row.getByText('Use 1 reset?')).toBeVisible();
	expect(attempts).toHaveLength(0);
	await row.getByRole('button', { name: 'Confirm', exact: true }).click();
	await expect(row.getByRole('status')).toHaveText('Reset applied');
	expect(attempts).toEqual([{ creditId: 'next', idempotencyKey: expect.stringMatching(/\S/) }]);
	await expect(row).toContainText('1 reset');
	await expect(row.locator('time')).toHaveText('Expires in 17d');
	await expect(usage.getByRole('meter', { name: 'Codex · 5h' })).toHaveAttribute('aria-valuenow', '0');
	await expect(codex).toHaveText('5h 0 1 reset');
});
