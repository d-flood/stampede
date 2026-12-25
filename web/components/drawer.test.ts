import { chatMarks } from '#lib/attention.ts';
import { saveRig } from '#lib/config.svelte.ts';
import type { Chat, Device } from '#lib/device.svelte.ts';
import { rememberHost } from '#lib/host-info.svelte.ts';
import { toolkit, updateToolkit } from '#lib/toolkit.svelte.ts';
import Drawer from '#lib/shell/Drawer.svelte';
import { createRawSnippet } from 'svelte';
import { expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { page } from 'vitest/browser';

test('an empty Drawer offers its Rigs, and a Terminal beside them or under Advanced', async () => {
	vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(Response.json([{ name: 'Claude', agent: 'claude-code' }, { name: 'Codex', agent: 'codex' }]));
	await saveRig({ name: 'Codex', agent: 'codex', mode: 'default', disabled_tools: [] });
	const send = vi.fn();
	const chatView = createRawSnippet(() => ({ render: () => '<div></div>' }));
	const view = await render(Drawer, { device: { send, listen: () => () => {} } as unknown as Device, chats: [], status: () => 'done', chatView, onclosechat: vi.fn(), onrigs: vi.fn() });
	await view.component.toggle();
	const drawer = view.getByRole('region', { name: 'Drawer' });
	await expect.element(drawer.getByText('Chats and Terminals that belong to no Project, for quick one-offs.')).toBeVisible();
	await drawer.getByRole('button', { name: 'Terminal', exact: true }).click();
	expect(send).toHaveBeenLastCalledWith({ type: 'terminal.create', owner: 'drawer' });
	await drawer.getByRole('button', { name: 'Codex', exact: true }).click();
	expect(send).toHaveBeenLastCalledWith({ type: 'chat.create', owner: 'drawer', rig: 'Codex' });

	rememberHost({ os: 'linux', home: '/home/user', edition: 'work', tools: ['terminals'], launchers: [] });
	const work = { version: '1.0.0', update: null, required: false, configured: true, phase: null, error: null, unchecked: false };
	updateToolkit([
		{ agent: 'claude-code', name: 'Claude Code', installed: true, signedIn: true, featured: true, work },
		{ agent: 'codex', name: 'Codex', installed: true, signedIn: true, featured: true, work: { ...work, required: true, update: '2.0.0' } }
	]);
	await expect.element(drawer.getByText('Chats that belong to no Project, for quick one-offs.')).toBeVisible();
	await expect.element(drawer.getByRole('button', { name: 'Terminal', exact: true })).not.toBeInTheDocument();
	send.mockClear();
	await drawer.getByRole('button', { name: 'New Drawer Tab' }).click();
	await page.getByRole('group', { name: 'Advanced' }).getByRole('menuitem', { name: 'New Terminal' }).click();
	expect(send).toHaveBeenLastCalledWith({ type: 'terminal.create', owner: 'drawer' });
	await expect.element(drawer.getByRole('button', { name: 'Claude', exact: true })).toBeVisible();
	await expect.element(drawer.getByRole('button', { name: 'Codex', exact: true })).not.toBeInTheDocument();

	const agent = (id: 'claude-code' | 'codex', done: boolean, details = {}) => ({ agent: id, name: id, installed: true, signedIn: done, featured: true, work: { ...work, configured: done, ...details } });
	updateToolkit([agent('claude-code', false), agent('codex', false)]);
	vi.spyOn(globalThis, 'fetch').mockImplementation(async () => Response.json(toolkit()));
	await drawer.getByRole('group', { name: 'Claude', exact: true }).getByRole('button', { name: 'Sign in' }).click();
	await drawer.getByRole('group', { name: 'ChatGPT', exact: true }).getByRole('button', { name: 'Sign in' }).click();
	updateToolkit([agent('claude-code', true), agent('codex', false, { phase: 'signingIn' })]);
	await expect.element(drawer.getByRole('button', { name: 'Claude', exact: true })).toBeVisible();
	await expect.element(drawer.getByText(/Finish signing in with your browser/)).toBeVisible();
	updateToolkit([agent('claude-code', true), agent('codex', false, { error: 'Sign-in didn’t finish.' })]);
	await expect.element(drawer.getByRole('alert')).toHaveTextContent('Sign-in didn’t finish.');
	updateToolkit([agent('claude-code', true), agent('codex', true)]);
	await expect.element(drawer.getByRole('button', { name: 'Codex', exact: true })).toBeVisible();
	await expect.element(drawer.getByRole('group', { name: 'ChatGPT', exact: true })).not.toBeInTheDocument();
});

test('a done Chat Tab carries its Attention list mark only while it needs attention', async () => {
	const chat = (id: string, title: string): Chat => ({
		id, owner: 'drawer', rig: 'Claude', agent: 'claude-code', status: 'done', created: 0, title,
		context: null, tokens: null, queued: [], queueRevision: 0, todos: [], answeredQuestions: [], settings: {}
	});
	const chatView = createRawSnippet(() => ({ render: () => '<div></div>' }));
	const view = await render(Drawer, { device: { send: vi.fn(), listen: () => () => {} } as unknown as Device, chats: [chat('a', 'Viewed'), chat('b', 'Finished'), chat('c', 'Broke')], status: () => 'done', marks: chatMarks([{ chatId: 'b', label: 'Claude', status: 'done' }, { chatId: 'c', label: 'Claude', status: 'done', failed: true }]), chatView, onclosechat: vi.fn(), onrigs: vi.fn() });
	const tabs = view.getByRole('tablist', { name: 'Drawer Tabs', includeHidden: true });
	await expect.element(tabs.getByRole('tab', { name: /^Viewed/, includeHidden: true }).getByTitle('done', { exact: true })).toBeInTheDocument();
	await expect.element(tabs.getByRole('tab', { name: /^Finished/, includeHidden: true }).getByTitle('done, unseen', { exact: true })).toBeInTheDocument();
	await expect.element(tabs.getByRole('tab', { name: /^Broke/, includeHidden: true }).getByTitle('failed', { exact: true })).toBeInTheDocument();
});
