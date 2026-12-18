import { join } from 'node:path';
import { expect, test } from './fixtures.ts';
import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { closeTab, expectCurrent, newTab, openProject } from './shell.ts';

test.use({ starterRigs: true });

test('only the Launchpad shows recents, and New Tab opens History from the menu, phone sheet and keyboard', async ({ page }, { project }) => {
	const phone = project.name === 'pixel';
	const item = phone ? 'button' : 'menuitem';
	const session = 'Continue investigating the manuscript transcription workflow';
	const limits: number[] = [];
	await page.routeWebSocket('**/ws', (socket) => {
		const server = socket.connectToServer();
		socket.onMessage((message) => {
			if (typeof message === 'string') {
				const data = JSON.parse(message);
				if (data.type === 'sessions.list' && data.limit) limits.push(data.limit);
			}
			server.send(message);
		});
		server.onMessage((message) => {
			if (typeof message === 'string') {
				const data = JSON.parse(message);
				if (data.type === 'sessions.listed') {
					socket.send(JSON.stringify({ ...data, sessions: [{ key: { agent: 'codex', store: '/codex', sessionId: 'past-session' }, project: { id: data.projectId, path: '/project' }, title: session, updatedAt: Date.now() }] }));
					return;
				}
			}
			socket.send(message);
		});
	});
	await openProject(page, 'alpha');
	const launchpad = page.getByRole('region', { name: 'alpha', exact: true });
	await expect(launchpad.getByRole('option', { name: /Continue investigating/ })).toBeVisible();
	await page.getByRole('button', { name: 'New Tab', exact: true }).click();
	const menu = phone ? page.getByRole('dialog', { name: 'New Tab' }) : page.getByRole('menu');
	const rigs = ['Claude Code', 'Codex'];
	const tools = ['Terminal', 'Browser', 'Open file', 'New document', 'History'];
	await expect(menu.getByText(session)).toHaveCount(0);
	for (const label of [...rigs, ...tools]) await expect(menu.getByRole(item, { name: label, exact: true })).toBeEnabled();
	expect(limits).toEqual([5]);
	await menu.getByRole(item, { name: 'History', exact: true }).click();
	const history = page.getByRole('dialog', { name: 'History', exact: true });
	await expect(history.getByRole('combobox')).toBeFocused();
	await expect(history.getByRole('option', { name: /Continue investigating/ })).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(history).toBeHidden();
	await page.keyboard.press('Control+T');
	const picker = page.getByRole('dialog', { name: 'New Tab', exact: true });
	await expect(picker.getByRole('combobox')).toBeFocused();
	await expect(picker.getByRole('option')).toHaveCount(rigs.length + tools.length);
	await expect(picker.getByText(session)).toHaveCount(0);
	await picker.getByRole('combobox').fill('History');
	await page.keyboard.press('Enter');
	await expect(history.getByRole('combobox')).toBeFocused();
	await page.keyboard.press('Escape');
	await expect(history).toBeHidden();

	await expect(launchpad.getByText(/^main · (clean|\d+ changed files?)$/)).toBeVisible();
	for (const label of tools.slice(0, 3)) await expect(launchpad.getByRole('button', { name: new RegExp(`^${label}`) })).toBeVisible();
	const recent = launchpad.getByRole('region', { name: 'Recent sessions' });
	await expect(recent.getByRole('combobox', { name: 'Search sessions' })).toBeVisible();
	await expect(recent.getByRole('option', { name: /^Continue investigating/ })).toBeVisible();
	for (const [index, label] of rigs.entries()) await expect(launchpad.getByRole('button').nth(index)).toHaveAccessibleName(label);

	const primary = launchpad.getByRole('button', { name: 'Claude Code', exact: true });
	await primary.click();
	await expectCurrent(page, 'Claude Code');
	await expect(launchpad).toHaveCount(0);
	await closeTab(page, 'Claude Code');
	await expect(launchpad).toBeVisible();
	if (!phone) await expect(primary).toBeFocused();
});

test('a Launchpad without Rigs offers Create a Rig, which opens Rigs settings', { tag: '@desktop' }, async ({ page }) => {
	await page.route('**/api/rigs', (route) => route.request().method() === 'GET' ? route.fulfill({ json: [] }) : route.fallback());
	await openProject(page, 'alpha');
	const launchpad = page.getByRole('region', { name: 'alpha', exact: true });
	await expect(launchpad.getByRole('button', { name: /^Terminal/ })).toBeVisible();
	await expect(launchpad.getByRole('button', { name: /^Browser/ })).toBeVisible();
	await expect(launchpad.getByRole('button', { name: /^Open file/ })).toBeVisible();
	await launchpad.getByRole('button', { name: /^Create a Rig/ }).click();
	const settings = page.getByRole('dialog', { name: 'Settings', exact: true });
	await expect(settings.getByRole('heading', { name: 'Rigs', exact: true })).toBeVisible();
});

test.describe('with the fake Agents', () => {
	test.use({ starterRigs: false });

	test('a found Session previews its matching turn and opens as a Dormant Chat at the match', { tag: '@desktop' }, async ({ page }, { project }) => {
		const name = `preview-${project.name}`;
		const path = join(process.env.STAMPEDE_E2E_ROOT!, 'projects', name);
		const sessions = `${process.env.STAMPEDE_E2E_ROOT}/claude/projects/${path.replace(/[^a-zA-Z0-9]/g, '-')}`;
		mkdirSync(path, { recursive: true });
		mkdirSync(sessions, { recursive: true });
		const sessionId = '3b0c5f7e-2d4a-4c6b-9e1f-8a7d6c5b4a39';
		const filler = 'Each witness carries its own readings into the apparatus, and the stemma has to account for every one of them. '.repeat(8);
		const entry = (type: string, uuid: string, parentUuid: string | null, message: object) => JSON.stringify({ type, uuid, parentUuid, isSidechain: false, cwd: path, sessionId, timestamp: new Date().toISOString(), message });
		const lines = Array.from({ length: 30 }, (_, turn) => [
			entry('user', `u${turn}`, turn ? `a${turn - 1}` : null, { role: 'user', content: `Question ${turn + 1}` }),
			entry('assistant', `a${turn}`, `u${turn}`, { id: `m${turn}`, role: 'assistant', content: [{ type: 'text', text: turn === 3 ? `The colophon names a quokka as scribe. ${filler}` : filler }], stop_reason: 'end_turn' })
		]).flat();
		writeFileSync(`${sessions}/${sessionId}.jsonl`, [...lines, JSON.stringify({ type: 'custom-title', customTitle: 'Witness survey', sessionId })].join('\n') + '\n');
		await openProject(page, name);

		const recent = page.getByRole('region', { name, exact: true }).getByRole('region', { name: 'Recent sessions' });
		await expect(recent.getByRole('option', { name: /Witness survey/ })).toBeVisible();
		const search = recent.getByRole('combobox', { name: 'Search sessions' });
		await search.fill('quokka');
		await expect(search).toHaveValue('quokka');
		await expect(recent.getByRole('option')).toHaveText([/Witness survey/]);
		const preview = recent.getByRole('region', { name: 'Session preview' });
		await expect(preview.getByRole('region', { name: /^User message/ })).toHaveText([/Question 3/, /Question 4/, /Question 5/]);
		await expect(preview.locator('.outlined')).toHaveText(/^The colophon names a quokka/);
		const panel = page.getByRole('tabpanel').filter({ has: page.getByRole('textbox', { name: 'Composer' }) });
		await expect(panel).toHaveCount(0);

		await page.keyboard.press('Enter');
		await expect(panel.getByText(/^The colophon names a quokka/)).toBeInViewport();
		await expect(panel.getByText('Question 30')).not.toBeInViewport();
		const marked = () => page.evaluate(() => [...(CSS.highlights.get('landing') ?? [])].map((range) => (range as Range).toString()));
		await expect.poll(marked).toEqual(['quokka']);

		const composer = panel.getByRole('textbox', { name: 'Composer' });
		await expect(composer).toHaveAttribute('placeholder', 'Message to resume this Session');
		await composer.fill('Greet the reader');
		await panel.getByRole('button', { name: 'Send' }).click();
		await expect(panel.getByText(/^Hello and welcome!/)).toBeVisible();
		await expect.poll(marked).toEqual([]);
	});

	test('a Dormant Session with a missing checkout stays intact on cancel and Fork', { tag: '@desktop' }, async ({ page, request }) => {
		const root = process.env.STAMPEDE_E2E_ROOT!;
		appendFileSync(join(root, 'config.toml'), '\n[[rig]]\nname = "Fake OpenCode"\nagent = "opencode"\nenv = { STAMPEDE_FAKE_FIXTURE = "stay" }\n');
		await expect.poll(async () => (await (await request.get('/api/rigs')).json()).some((rig: { name: string }) => rig.name === 'Fake OpenCode')).toBe(true);
		const git = (...args: string[]) => execFileSync('git', ['-C', join(root, 'projects', 'alpha'), ...args]);
		git('worktree', 'add', '-q', '-b', 'outside', '../external');
		mkdirSync(join(root, 'projects', 'external', 'inside'));
		await openProject(page, 'alpha');
		await newTab(page, 'Fake OpenCode');
		await page.getByRole('textbox', { name: 'Composer' }).fill('Review the manuscript');
		await page.getByRole('button', { name: 'Send', exact: true }).click();
		await expect(page.getByText('Inside checkout.')).toBeVisible();
		await expect(page.getByRole('tab', { name: 'Checkout tour' }).getByTitle('done')).toBeVisible();
		await closeTab(page, 'Checkout tour');
		await expect(page.getByRole('option', { name: /Checkout tour/ })).toBeVisible();
		git('worktree', 'remove', '--force', '../external');
		await page.reload();
		await page.getByRole('navigation', { name: 'Projects' }).getByRole('button', { name: 'alpha', exact: true }).click();
		await page.getByRole('option', { name: /Checkout tour/ }).click();
		const choose = page.getByRole('button', { name: 'Choose checkout…' });
		const dialog = page.getByRole('dialog', { name: 'Choose checkout' });
		const select = async () => {
			await choose.click();
			await dialog.getByRole('combobox', { name: 'Checkout' }).selectOption({ index: 1 });
			await expect(dialog.getByText(/can’t resume/)).toBeVisible();
		};
		await select();
		await dialog.getByRole('button', { name: 'Cancel' }).click();
		await expect(page.getByText('Inside checkout.')).toBeVisible();
		await expect(page.getByRole('tab')).toHaveCount(1);
		await select();
		await dialog.getByRole('button', { name: 'Fork with context' }).click();
		await expect(page.getByRole('tab')).toHaveCount(2);
		await page.getByRole('tab', { name: 'Checkout tour' }).click();
		await expect(choose).toBeVisible();
		await expect(page.getByText('Inside checkout.')).toBeVisible();
	});
});
