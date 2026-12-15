import { expect, test } from './fixtures.ts';
import { openProject } from './shell.ts';

test('waking replaces a silent socket and reconnects until a Host answers', { tag: '@desktop' }, async ({ page }) => {
	let connections = 0;
	let silenced = false;
	const now = Date.now();
	await page.clock.install({ time: now });
	await page.routeWebSocket('**/ws', (socket) => {
		if (++connections === 2) return;
		const first = connections === 1;
		const server = socket.connectToServer();
		socket.onMessage((data) => !(first && silenced) && server.send(data));
		server.onMessage((data) => !(first && silenced) && socket.send(data));
	});
	await openProject(page, 'alpha');
	const reconnecting = page.getByRole('status').filter({ hasText: 'Reconnecting…' });
	await page.clock.pauseAt(now + 60_000);
	silenced = true;
	await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
	await page.clock.fastForward(1_500);
	await expect(reconnecting).toBeVisible();
	await expect.poll(() => connections).toBe(2);
	await page.clock.fastForward(10_000);
	await expect(reconnecting).toBeHidden();
	expect(connections).toBe(3);
});
