import { chooseThread, updateAssistants, type Thread } from '#lib/assistants.svelte.ts';
import { chatMarks } from '#lib/attention.ts';
import { saveRig } from '#lib/config.svelte.ts';
import type { Chat, Device, ServerMessage } from '#lib/device.svelte.ts';
import { rememberHost } from '#lib/host-info.svelte.ts';
import { toolkit, updateToolkit } from '#lib/toolkit.svelte.ts';
import Home from '#lib/shell/Home.svelte';
import Drawer from '#lib/shell/Drawer.svelte';
import { createRawSnippet } from 'svelte';
import { expect, onTestFinished, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { page, userEvent } from 'vitest/browser';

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
	await expect.element(drawer.getByText('Waiting for sign-in…')).toBeVisible();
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

test('a Thread keeps its earlier messages through a closed Chat and a reviewed new Session', async () => {
	const key = (sessionId: string) => ({ agent: 'claude-code' as const, store: 'home', sessionId });
	const thread: Thread = { id: 'garden', title: 'Garden', default: false, chatId: 'one', sessions: [{ key: key('first') }, { key: key('second'), began: 'clean' }] };
	const chat: Chat = {
		id: 'one', owner: { assistant: 'home' }, rig: 'Claude', agent: 'claude-code', status: 'working', created: 0, sessionStore: 'home', agentSession: 'second',
		context: null, tokens: null, queued: [], queueRevision: 0, todos: [], answeredQuestions: [], settings: {}
	};
	vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(Response.json([{ name: 'Claude', agent: 'claude-code' }, { name: 'Codex', agent: 'codex' }]));
	await saveRig({ name: 'Codex', agent: 'codex', mode: 'default', disabled_tools: [] });
	updateAssistants([{ id: 'home', scope: 'home', defaultRig: 'Claude', revision: 1, threads: [thread] }]);
	chooseThread('home', thread.id);
	onTestFinished(() => updateAssistants([]));
	const send = vi.fn();
	const listeners = new Set<Parameters<Device['listen']>[0]>();
	const hear = (message: ServerMessage) => { for (const listener of [...listeners]) listener.message?.(message); };
	const device = { connection: 'connected', send, listen: (listener: Parameters<Device['listen']>[0]) => (listeners.add(listener), () => listeners.delete(listener)) } as unknown as Device;
	const onclosechat = vi.fn();
	const chatView = createRawSnippet(() => ({ render: () => '<div></div>' }));
	const view = await render(Home, { device, showing: true, drawerOpen: false, onshow: vi.fn(), threadChats: [chat], status: () => 'working', chatView, onclosechat, onrigs: vi.fn() });
	await view.rerender({ showing: false });
	expect(send).not.toHaveBeenCalled();
	expect(onclosechat).not.toHaveBeenCalled();
	await view.rerender({ showing: true });
	view.component.closeActiveTab();
	expect(onclosechat).toHaveBeenCalledWith(chat);

	await view.rerender({ threadChats: [] });
	expect(send).toHaveBeenLastCalledWith({ type: 'thread.open', threadId: 'garden' });
	hear({ type: 'assistant.error', assistantId: 'home', error: 'That Session can’t resume.' });
	const home = view.getByRole('region', { name: 'Home' });
	await expect.element(home.getByRole('alert')).toHaveTextContent('That Session can’t resume.');
	const reply = (sessionId: string, before: number | null, start: number, texts: string[]) => hear({ type: 'thread.earlier', threadId: 'garden', key: key(sessionId), before, start, items: texts.map((text) => ({ kind: 'text', text, phase: 'final', streaming: false })), answered: [] });
	const asked = (sessionId: string, before?: number) => expect.poll(() => send.mock.lastCall).toEqual([{ type: 'thread.earlier', threadId: 'garden', key: key(sessionId), before }]);
	await asked('second');
	reply('second', null, 1, ['Fourth']);
	await asked('second', 1);
	reply('second', 1, 0, ['Third']);
	reply('second', 1, 0, ['Third']);
	await asked('first');
	reply('first', null, 0, ['First', 'Second']);
	const history = () => [...document.querySelectorAll('[data-earlier] :is(.text, h3)')].map((node) => node.textContent?.trim());
	await expect.poll(history).toEqual(['First', 'Second', 'New Claude Code Session', 'Third', 'Fourth']);

	updateAssistants([{ id: 'home', scope: 'home', defaultRig: 'Claude', revision: 2, threads: [{ ...thread }] }]);
	await home.getByRole('button', { name: 'New Session…' }).click();
	const dialog = page.getByRole('dialog', { name: 'New Session' });
	const start = dialog.getByRole('button', { name: 'Start Session' });
	await expect.element(start).toBeDisabled();
	await dialog.getByRole('combobox', { name: 'Rig' }).selectOptions('Codex');
	await dialog.getByRole('textbox', { name: 'Handoff' }).fill('Only this.');
	send.mockClear();
	await dialog.getByRole('button', { name: 'Cancel' }).click();
	await expect.element(dialog).not.toBeInTheDocument();
	expect(send).not.toHaveBeenCalled();
	await home.getByRole('button', { name: 'New Session…' }).click();
	await dialog.getByRole('combobox', { name: 'Rig' }).selectOptions('Codex');
	await dialog.getByRole('textbox', { name: 'Handoff' }).fill('Only this.');
	await start.click();
	expect(send).toHaveBeenLastCalledWith({ type: 'thread.renew', threadId: 'garden', chatId: 'one', rig: 'Codex', handoff: 'Only this.' });
	hear({ type: 'thread.renew.error', threadId: 'garden', error: 'Codex isn’t signed in.' });
	await expect.element(dialog.getByRole('alert')).toHaveTextContent('Codex isn’t signed in.');
	await expect.element(dialog.getByRole('textbox', { name: 'Handoff' })).toHaveValue('Only this.');

	await dialog.getByRole('button', { name: 'Cancel' }).click();
	await view.rerender({ threadChats: [{ ...chat, status: 'done' }] });
	view.component.newSession();
	await expect.element(dialog).toBeVisible();
	hear({ type: 'chat.capabilities', chatId: 'one', capabilities: { ready: true, models: [], efforts: [], speeds: [], ultracode: false, modes: [], commands: [], forks: false, rewinds: false, compacts: false, sideQuestions: true } });
	await dialog.getByRole('button', { name: 'Draft with Claude Code' }).click();
	expect(send).toHaveBeenLastCalledWith({ type: 'chat.handoff', chatId: 'one', rig: 'Claude', focus: '' });
	await expect.element(start).toBeDisabled();
	hear({ type: 'chat.handoff.drafted', chatId: 'one', text: 'Friday needs a caterer.' });
	await expect.element(dialog.getByRole('textbox', { name: 'Handoff' })).toHaveValue('Friday needs a caterer.');
	await expect.element(start).toBeEnabled();

	await dialog.getByRole('button', { name: 'Cancel' }).click();
	updateAssistants([{ id: 'home', scope: 'home', defaultRig: 'Claude', revision: 1, threads: [{ ...thread, copied: [{ id: 'beta', path: '/home/me/beta', current: true }] }] }]);
	view.component.newSession();
	await expect.element(dialog.getByRole('radio', { name: 'Clean start' })).toBeChecked();
	await dialog.getByRole('radio', { name: 'Handoff' }).click();
	await expect.element(dialog.getByText('A Handoff can repeat what this Session read from beta, which you excluded from Home.')).toBeVisible();

	await dialog.getByRole('button', { name: 'Cancel' }).click();
	view.component.newThread();
	const naming = page.getByRole('dialog', { name: 'New Thread' });
	await naming.getByRole('textbox', { name: 'Name' }).fill('Surprise');
	await expect.element(naming.getByRole('combobox', { name: 'Rig' })).toHaveValue('Claude');
	await naming.getByRole('combobox', { name: 'Rig' }).selectOptions('Codex');
	await naming.getByRole('switch', { name: 'Temporary' }).click();
	await expect.element(naming.getByText('The Agent still keeps its own record of the conversation, and so does your History.')).toBeVisible();
	await naming.getByRole('button', { name: 'Create' }).click();
	expect(send).toHaveBeenLastCalledWith({ type: 'thread.create', assistantId: 'home', title: 'Surprise', rig: 'Codex', temporary: true });
	await expect.element(naming.getByRole('button', { name: 'Create' })).toBeDisabled();
});

test('removing a Thread carries out only the preview the user last saw', async () => {
	const rule = { id: 'brief', label: 'Stand-up', trigger: { kind: 'weekly', time: '09:00', days: ['mon'], zone: 'UTC' }, revision: 1, status: 'scheduled', effect: 'pauses', redirectable: true };
	const seen = { name: 'Trip', chats: [{ title: 'Trip', working: true, queued: 0 }], linked: [{ id: 'fix', title: 'Fix the bug', path: '/beta', cancelled: false, open: true }], directions: [], summaries: 0, facts: 1, consolidates: false, automations: [rule], token: 'old' };
	const added = { ...rule, id: 'late', label: 'Water the plants' };
	const decisions: unknown[] = [];
	const host = vi.spyOn(globalThis, 'fetch');
	onTestFinished(() => host.mockRestore());
	host.mockImplementation(async (url, init) => {
		if (String(url).endsWith('/destinations')) return Response.json([{ kind: 'thread', id: 'general', title: 'General' }, { kind: 'thread', id: 'trip', title: 'Trip' }]);
		if (init?.method !== 'POST') return Response.json(decisions.length ? { ...seen, automations: [rule, added], token: 'new' } : seen);
		decisions.push(JSON.parse(String(init.body)));
		return decisions.length === 1 ? new Response('Something here changed since you last saw it.', { status: 409 }) : new Response(null, { status: 204 });
	});
	updateAssistants([{ id: 'home', scope: 'home', defaultRig: 'Claude', revision: 1, threads: [{ id: 'general', title: 'General', default: true, sessions: [] }, { id: 'trip', title: 'Trip', default: false, sessions: [] }] }]);
	onTestFinished(() => updateAssistants([]));
	const chatView = createRawSnippet(() => ({ render: () => '<div></div>' }));
	const view = await render(Home, { showing: true, drawerOpen: false, onshow: vi.fn(), device: { send: vi.fn(), listen: () => () => {} } as unknown as Device, threadChats: [], status: () => 'done', chatView, onclosechat: vi.fn(), onrigs: vi.fn() });
	const remove = async (thread: string) => {
		await view.getByRole('tab', { name: thread }).click({ button: 'right' });
		await expect.element(page.getByRole('menuitem', { name: thread === 'General' ? 'Default Rig…' : 'New Session…' })).toBeVisible();
		if (thread === 'General') await expect.element(page.getByRole('menuitem', { name: 'New Session…' })).not.toBeInTheDocument();
		return page.getByRole('menuitem', { name: 'Remove Thread…' });
	};
	await expect.element(await remove('General')).not.toBeInTheDocument();
	await userEvent.keyboard('{Escape}');
	await (await remove('Trip')).click();
	const dialog = page.getByRole('dialog', { name: 'Remove “Trip”?' });
	await expect.element(dialog.getByText('“Fix the bug” carries on in beta, and only you direct it.')).toBeVisible();
	const brief = dialog.getByRole('listitem', { name: 'Stand-up' }).getByRole('combobox');
	await expect.element(brief).toHaveValue('quiet');
	await expect.element(brief.getByRole('option', { name: 'General' })).toBeInTheDocument();
	expect(brief.getByRole('option', { name: 'Trip' }).query()).toBeNull();
	await brief.selectOptions('General');
	const confirm = dialog.getByRole('button', { name: 'Remove Thread' });
	await confirm.click();
	await expect.element(dialog.getByRole('alert')).toMatchTextContent('changed since you last saw it');
	await expect.element(dialog.getByRole('listitem', { name: 'Water the plants' })).toBeVisible();
	await confirm.click();
	await expect.element(dialog).not.toBeInTheDocument();
	const redirects = { brief: { kind: 'thread', id: 'general' } };
	expect(decisions).toEqual([{ token: 'old', redirects }, { token: 'new', redirects }]);
});
