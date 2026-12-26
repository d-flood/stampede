import Settings, { openSettings } from '#lib/shell/Settings.svelte';
import WorkAgents from '#lib/shell/WorkAgents.svelte';
import type { Device } from '#lib/device.svelte.ts';
import type { Update } from '#lib/git.ts';
import { hostInfo, rememberHost } from '#lib/host-info.svelte.ts';
import { updateToolkit, type ToolkitAgent } from '#lib/toolkit.svelte.ts';
import { expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { page } from 'vitest/browser';

test('only an MSIX Host offers separate provider and Stampede reporting links', async ({ onTestFinished }) => {
	const previous = hostInfo();
	onTestFinished(() => rememberHost(previous));
	const host = { os: 'windows', home: 'C:\\Users\\test', edition: 'work' } as const;
	rememberHost(host);
	render(Settings, { running: { version: '1.0.0', released: true, bundled: true } });
	openSettings('general');
	const settings = page.getByRole('dialog', { name: 'Settings' });
	await expect.element(settings.getByText('Stampede Work 1.0.0')).toBeVisible();
	const report = settings.getByRole('button', { name: 'Report content' });
	expect(report.elements()).toHaveLength(0);

	rememberHost({ ...host, msix: true });
	await report.click();
	const dialog = page.getByRole('dialog', { name: 'Report content' });
	await expect.element(dialog.getByRole('link', { name: /OpenAI/ })).toHaveAttribute('href', 'https://openai.com/form/report-content/');
	await expect.element(dialog.getByRole('link', { name: /Anthropic/ })).toHaveAttribute('href', 'https://claude.com/form/anthropic-content-reporting');
	await expect.element(dialog.getByRole('link', { name: /Stampede/ })).toHaveAttribute('href', 'https://davidaflood.com/contact');
});

test('a Release lists what changed and names the Chats it interrupts before applying', async () => {
	const send = vi.fn();
	const update: Update = {
		kind: 'release',
		version: '0.3.1',
		entries: [{ version: '0.3.1', notes: ['Chats stream faster.'] }, { version: '0.3.0', notes: ['Update from Settings.'] }],
		endsTerminals: false,
		state: 'available',
		interrupts: [{ chatId: 'chat', owner: { project: 'project' }, title: 'Port the parser' }]
	};
	render(Settings, { update, device: { send } as unknown as Device });
	openSettings('general');
	const settings = page.getByRole('dialog', { name: 'Settings' });
	const entries = settings.getByRole('region', { name: "What's new" });
	await expect.element(entries.getByText('Chats stream faster.')).toBeVisible();
	await expect.element(entries.getByText('Update from Settings.')).toBeInTheDocument();

	await settings.getByRole('button', { name: 'Update', exact: true }).click();
	const confirm = page.getByRole('dialog', { name: 'Update Stampede?' });
	await expect.element(confirm.getByText('Port the parser')).toBeVisible();
	expect(send).not.toHaveBeenCalled();
	await confirm.getByRole('button', { name: 'Update', exact: true }).click();
	expect(send).toHaveBeenCalledWith({ type: 'update.apply', version: '0.3.1', endsTerminals: false, interrupts: ['chat'] });
});

test('a source build keeps the rebuild notice and offers no Update button', async () => {
	render(Settings, { update: { kind: 'source', behind: 2, subjects: ['Third', 'Second'], pulled: false, head: 'abc' } });
	openSettings('general');
	const settings = page.getByRole('dialog', { name: 'Settings' });
	await expect.element(settings.getByText('2 new commits on origin. Pull, then run ./rebuild.')).toBeVisible();
	expect(settings.getByRole('button', { name: 'Update', exact: true }).elements()).toHaveLength(0);
});

test('Agent login management shows accounts, interactive code/device sign-in, details, switching, and Terminal escape hatch', async ({ onTestFinished }) => {
	const previous = hostInfo();
	onTestFinished(() => {
		rememberHost(previous);
		updateToolkit([]);
	});
	rememberHost({ os: 'linux', home: '/home/user', edition: 'stampede', tools: ['terminals'], launchers: [] });
	const posted: unknown[] = [];
	const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (_url, init) => {
		if (init?.body) posted.push(JSON.parse(String(init.body)));
		return Response.json(entries);
	});
	onTestFinished(() => fetchSpy.mockRestore());

	const base = { version: '1.6.4', update: null, required: false, configured: true, phase: null, error: null, errorDetail: null, auth: null, unchecked: false };
	let entries: ToolkitAgent[] = [
		{
			agent: 'antigravity', name: 'Google Antigravity', installed: true, signedIn: true, featured: false,
			account: { identity: 'alice@example.com', detail: 'Google', method: 'oauth', canSignOut: true },
			work: { ...base }
		},
		{
			agent: 'codex', name: 'Codex', installed: true, signedIn: false, featured: true,
			work: { ...base, version: '0.180.0', phase: 'signingIn', auth: { kind: 'deviceCode', url: 'https://auth.openai.com/device', code: 'ABCD-1234' } }
		},
		{
			agent: 'claude-code', name: 'Claude Code', installed: true, signedIn: false, featured: true,
			work: { ...base, version: '2.1.0', error: 'token exchange failed: invalid_grant', errorDetail: 'Error: token exchange failed: invalid_grant' }
		},
		{
			agent: 'opencode', name: 'OpenCode', installed: true, signedIn: true, featured: false,
			account: { identity: 'OpenAI', detail: 'Work', method: 'oauth', canSignOut: false },
			integrations: [{
				id: 'openai', name: 'OpenAI',
				accounts: [
					{ id: 'cred-1', label: 'Work', method: 'oauth', active: true, identity: 'work@example.com' },
					{ id: 'cred-2', label: 'Personal', method: 'oauth', active: false, identity: 'me@example.com' }
				]
			}],
			work: { ...base, version: '2.6.7' }
		}
	];
	updateToolkit(entries);
	const onterminal = vi.fn();
	const view = await render(WorkAgents, { settings: true, onterminal });

	// Signed-in account identity & menu actions
	const agy = view.getByRole('group', { name: 'Google Antigravity', exact: true });
	await expect.element(agy.getByText('alice@example.com · Google')).toBeVisible();
	await agy.getByRole('button', { name: 'More actions for Google Antigravity' }).click();
	await page.getByRole('menuitem', { name: 'Sign out' }).click();
	const confirm = page.getByRole('dialog', { name: 'Sign out of Google Antigravity?' });
	await confirm.getByRole('button', { name: 'Sign out' }).click();
	expect(posted.at(-1)).toEqual({ action: 'signOut', agent: 'antigravity', credentialId: undefined });

	// Device-code prompt
	const codex = view.getByRole('group', { name: 'Codex', exact: true });
	await expect.element(codex.getByText('ABCD-1234')).toBeVisible();
	await codex.getByRole('button', { name: 'Cancel' }).click();
	expect(posted.at(-1)).toEqual({ action: 'cancel', agent: 'codex' });

	// Error detail disclosure & Terminal escape hatch
	const claude = view.getByRole('group', { name: 'Claude Code', exact: true });
	await expect.element(claude.getByRole('alert')).toHaveTextContent('token exchange failed: invalid_grant');
	await claude.getByRole('button', { name: 'Show details' }).click();
	await expect.element(claude.getByText('Error: token exchange failed: invalid_grant')).toBeVisible();
	await claude.getByRole('button', { name: 'Open in Terminal' }).click();
	expect(onterminal).toHaveBeenCalledWith('claude-code', 'signin');

	// OpenCode native account switching
	const opencode = view.getByRole('group', { name: 'OpenCode', exact: true });
	await opencode.getByRole('button', { name: 'Use', exact: true }).click();
	expect(posted.at(-1)).toMatchObject({ action: 'switchAccount', agent: 'opencode', credentialId: 'cred-2' });

	// Switching signs out first, so it asks
	await agy.getByRole('button', { name: 'More actions for Google Antigravity' }).click();
	await page.getByRole('menuitem', { name: 'Switch account' }).click();
	expect(posted.at(-1)).toMatchObject({ agent: 'opencode' });
	await page.getByRole('dialog', { name: 'Switch account for Google Antigravity?' }).getByRole('button', { name: 'Switch account' }).click();
	expect(posted.at(-1)).toMatchObject({ action: 'switchAccount', agent: 'antigravity' });

	// Paste-code prompt submits authorization code
	entries = entries.map((entry) => entry.agent === 'antigravity'
		? { ...entry, signedIn: false, account: null, work: { ...base, phase: 'signingIn', auth: { kind: 'pasteCode', url: 'https://accounts.google.com/o/oauth2/auth', prompt: 'Paste code from Google', submitting: false } } }
		: entry
	);
	updateToolkit(entries);
	await agy.getByRole('textbox', { name: 'Authorization code' }).fill('my-auth-code');
	await agy.getByRole('button', { name: 'Continue' }).click();
	expect(posted.at(-1)).toEqual({ action: 'submitCode', agent: 'antigravity', code: 'my-auth-code' });
});
