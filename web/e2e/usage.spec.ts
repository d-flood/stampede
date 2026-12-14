import type { Reading, ResetCredits, ServerMessage } from '#lib/device.svelte.ts';
import { expect, test } from './fixtures.ts';
import { showProjects } from './shell.ts';

test('redeeming a Codex reset from the popover updates the Usage row', { tag: '@phone' }, async ({ page }) => {
	const now = Date.now();
	let credits: ResetCredits | null = { availableCount: 2, creditId: 'next' };
	let readings: Reading[] = [{ agent: 'codex', window: 'five-hour', used: 1, readAt: now }];
	let update = () => {};
	const attempts: { idempotencyKey: string; creditId?: string }[] = [];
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
		credits = { availableCount: 1, creditId: 'later' };
		readings = [{ ...readings[0], used: 0 }];
		update();
		await route.fulfill({ json: 'reset' });
	});
	await page.goto('/');
	await showProjects(page);
	const usage = page.getByRole('region', { name: 'Usage windows' });
	await expect(usage).toBeInViewport();
	const codex = usage.getByRole('group', { name: 'Codex', exact: true });
	await expect(codex).toHaveText('5h 100% 2 resets');
	await expect.poll(() => usage.locator('.row').evaluate((node) => node.scrollWidth <= node.clientWidth && node.scrollHeight <= node.clientHeight)).toBe(true);
	await usage.getByRole('button', { name: 'Usage details' }).click();
	const details = page.getByRole('dialog', { name: 'Usage details' });
	const row = details.locator('.resets');
	await expect(row).toContainText('2 resets');
	await row.getByRole('button', { name: 'Use a reset' }).click();
	await expect(row.getByText('Use 1 reset?')).toBeVisible();
	expect(attempts).toHaveLength(0);
	await row.getByRole('button', { name: 'Confirm', exact: true }).click();
	await expect(row.getByRole('status')).toHaveText('Reset applied');
	expect(attempts).toEqual([{ creditId: 'next', idempotencyKey: expect.stringMatching(/\S/) }]);
	await expect(row).toContainText('1 reset');
	await expect(usage.getByRole('meter', { name: 'Codex · 5h' })).toHaveAttribute('aria-valuenow', '0');
	await expect(codex).toHaveText('5h 0% 1 reset');
});
