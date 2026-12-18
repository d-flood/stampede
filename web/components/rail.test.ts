import ProjectRow from '#lib/shell/ProjectRow.svelte';
import type { ChatSummary, Device, Project } from '#lib/device.svelte.ts';
import { labels, worktrees } from '#lib/projects.ts';
import { arrange, railRows } from '#lib/shell/attention-list.ts';
import { tabKey } from '#lib/tabs.ts';
import Rail from '#lib/shell/Rail.svelte';
import { loadSidebarPreferences, projectPlacement, projectRail, tabPlacement } from '#lib/sidebar.svelte.ts';
import { expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import RailTabs from './RailTabs.svelte';
import { page, userEvent } from 'vitest/browser';

type Cloud = NonNullable<Project['cloud']>;

const parent: Project = { id: 'p', path: '/home/david/repos/stampede' };
const cloud = (rest: Partial<Cloud>): Cloud => ({ setup: 'ready', setupTerminal: null, state: 'awake', reason: null, tip: null, inSync: true, ...rest });
const rows: { branch: string; cloud: Cloud; text?: string; hollow: boolean }[] = [
	{ branch: 'gone', cloud: cloud({ state: 'gone', setup: 'failed', inSync: false }), text: 'gone', hollow: true },
	{ branch: 'unreachable', cloud: cloud({ state: 'unreachable', setup: 'failed' }), text: 'unreachable', hollow: true },
	{ branch: 'failed', cloud: cloud({ setup: 'failed', state: 'asleep', inSync: false }), text: 'setup failed', hollow: false },
	{ branch: 'creating', cloud: cloud({ setup: 'creating', inSync: false }), text: 'setting up', hollow: false },
	{ branch: 'running', cloud: cloud({ setup: 'running', state: 'asleep' }), text: 'setting up', hollow: false },
	{ branch: 'diverged', cloud: cloud({ inSync: false, state: 'asleep' }), text: 'out of sync', hollow: false },
	{ branch: 'asleep', cloud: cloud({ state: 'asleep' }), text: 'asleep', hollow: true },
	{ branch: 'awake', cloud: cloud({}), hollow: false }
];

test('a Cloud Host worktree tile under its parent shows the cloud mark and its state', async () => {
	const projects: Project[] = [
		parent,
		{ id: 'local', path: '/w/local', worktree: { parent: 'p', branch: 'local' } },
		...rows.map(({ branch, cloud }) => ({ id: branch, host: branch, path: `/w/${branch}`, worktree: { parent: 'p', branch }, cloud }))
	];
	const tiles = worktrees(projects, {}, [], () => 'done', new Map()).get('p')!;
	const view = await render(ProjectRow, {
		project: parent,
		label: 'stampede',
		labels: labels(projects),
		tiles,
		epics: [],
		root: true,
		focused: 'p',
		onfocus: vi.fn(),
		onclose: vi.fn(),
		ondelete: vi.fn(),
		onsetup: vi.fn(),
		onworktree: vi.fn(),
		onmenu: vi.fn(),
		onicon: vi.fn()
	});
	const group = view.getByRole('group', { name: 'Worktrees of stampede' });
	const local = group.getByRole('button', { name: 'local', exact: true });
	await expect.element(local).toBeVisible();
	await expect.element(local).toHaveAttribute('title', 'local');
	expect(local.element().querySelector('.cloud')).toBeNull();
	for (const { branch, text, hollow } of rows) {
		const description = [branch, 'on a Cloud Host', text].filter(Boolean).join(', ');
		const tile = group.getByRole('button', { name: description, exact: true });
		await expect.element(tile).toHaveAttribute('title', description);
		const mark = tile.element().querySelector<HTMLElement>('.cloud');
		await expect.element(mark!).toBeVisible();
		expect(mark!.classList.contains('hollow'), branch).toBe(hollow);
	}

	await view.rerender({ wide: true, focused: 'local', working: true });
	const head = view.getByRole('button', { name: 'stampede', exact: true }).element().parentElement!;
	const sibling = group.getByRole('button', { name: /awake/ }).element();
	const fill = (node: Element) => getComputedStyle(node).backgroundColor;
	expect(fill(head)).toBe(fill(sibling));
	expect(fill(local.element())).not.toBe(fill(head));
	await view.rerender({ focused: 'p' });
	expect(fill(local.element())).toBe(fill(sibling));
	expect(fill(head)).not.toBe(fill(sibling));
});

test('the expanded Project rail reopens at the width it was given', async () => {
	const props = { projects: [parent], labels: labels([parent]), worktrees: new Map(), epics: {}, roots: new Set<string>(), working: new Set<string>(), background: new Set<string>(), needs: new Map(), trunks: {}, onfocus: vi.fn(), onreorder: vi.fn(), onclose: vi.fn(), ondelete: vi.fn(), onsetup: vi.fn(), onworktree: vi.fn(), onmenu: vi.fn(), onpick: vi.fn(), onicon: vi.fn() };
	const first = await render(Rail, { ...props, open: true });
	const rail = first.getByRole('navigation', { name: 'Projects' });
	const initial = rail.element().clientWidth;
	(first.getByRole('separator', { name: 'Resize project rail' }).element() as HTMLElement).focus();
	await userEvent.keyboard('{ArrowRight}{ArrowRight}');
	await expect.poll(() => rail.element().clientWidth).toBe(initial + 32);
	await first.getByRole('button', { name: 'Collapse project rail' }).click();
	await expect.poll(() => rail.element().clientWidth).toBeLessThan(100);
	await first.unmount();

	projectRail.width = undefined;
	loadSidebarPreferences();
	const second = await render(Rail, props);
	await second.getByRole('button', { name: 'Expand project rail' }).click();
	await expect.poll(() => second.getByRole('navigation', { name: 'Projects' }).element().clientWidth).toBe(initial + 32);
});

test('matching entries highlight without opening a Chat and the last Peek keeps its anchor', async () => {
	const chats: ChatSummary[] = ['p', 'q'].map((project) => ({
		id: project, owner: { project }, agent: 'claude-code', rig: 'Claude', status: 'done', created: 1
	}));
	const items = [{ projectId: 'p', chatId: 'p', label: 'Claude', status: 'done' as const }];
	const onattend = vi.fn();
	const onpeek = vi.fn();
	const send = vi.fn();
	const device = { connection: 'connected', send, listen: () => () => {} } as unknown as Device;
	const view = await render(RailTabs, { chats, items, device, onattend, onpeek });
	const tab = view.getByRole('tab');
	const alert = view.getByRole('group', { name: 'Needs attention' });
	const row = alert.getByRole('listitem');
	const alpha = view.getByRole('list', { name: 'Chats in alpha' }).getByRole('listitem');
	const beta = view.getByRole('list', { name: 'Chats in beta' }).getByRole('listitem');
	await tab.hover();
	await expect.element(row).toHaveAttribute('data-linked');
	await expect.element(alpha).toHaveAttribute('data-linked');
	await expect.element(beta).not.toHaveAttribute('data-linked');
	await beta.hover();
	await expect.element(alpha).not.toHaveAttribute('data-linked');
	await userEvent.unhover(beta);
	await userEvent.keyboard('{Tab}{Tab}');
	await expect.element(row.getByRole('button', { name: /Claude/ })).toHaveFocus();
	await expect.element(tab.element().parentElement!).toHaveAttribute('data-linked');
	await expect.element(alpha).toHaveAttribute('data-linked');
	expect(onattend).not.toHaveBeenCalled();
	expect(onpeek).not.toHaveBeenCalled();
	expect(send).not.toHaveBeenCalled();

	await row.hover();
	const anchor = row.element();
	const top = anchor.getBoundingClientRect().top;
	await row.getByRole('button', { name: 'Peek' }).click();
	const peek = page.getByRole('dialog', { name: 'Peek' });
	await expect.element(peek.getByRole('button', { name: 'Close' })).toBeVisible();
	await peek.hover();
	await view.rerender({ chats: [{ ...chats[0], owner: { project: 'q' } }, chats[1]], items: [{ ...items[0], projectId: 'q' }] });
	await expect.element(peek).toMatchTextContent('beta');
	expect(row.element()).toBe(anchor);
	await view.rerender({ chats, items: [] });
	expect(row.element()).toBe(anchor);
	expect(anchor.getBoundingClientRect().top).toBe(top);
	await expect.element(peek).toBeVisible();
	await peek.getByRole('button', { name: 'Close' }).click();
	await expect.element(alert).not.toBeInTheDocument();
	await expect.element(alpha).toBeVisible();
});

test('background Tabs start listed, fold into their count and Top leaves waiting Chats in Needs attention', async () => {
	const chats: ChatSummary[] = [{ id: 'chat', owner: { project: 'q' }, agent: 'claude-code', rig: 'Claude', status: 'waiting', created: 1 }];
	const items = [{ projectId: 'q', chatId: 'chat', label: 'Claude', status: 'waiting' as const }];
	const onattend = vi.fn();
	const rail = {
		focused: 'p', groups: [], side: 'left' as const, chats: true, others: true,
		otherIds: () => ['notes.txt', 'draft.txt'], grab: vi.fn(),
		entry: (_owner: string, id: string) => ({
			display: { variant: 'editor' as const, label: id }, menu: [], select: onattend, close: vi.fn(), keydown: vi.fn()
		})
	};
	const view = await render(RailTabs, { chats, items, rail, device: {} as Device, onattend, onpeek: vi.fn() });
	const beta = view.getByRole('list', { name: 'Tabs in beta' });
	await expect.element(beta.getByRole('button', { name: /Claude/ })).toBeVisible();
	const notes = beta.getByRole('button', { name: 'notes.txt', exact: true });
	await expect.element(notes).toBeVisible();
	await beta.getByRole('button', { name: '2 Tabs' }).click();
	await expect.element(notes).not.toBeInTheDocument();
	expect(onattend).not.toHaveBeenCalled();
	await view.rerender({ rail: { ...rail, chats: false, others: false } });
	await expect.element(view.getByRole('button', { name: '2 Tabs' })).not.toBeInTheDocument();
	await expect.element(view.getByRole('group', { name: 'Needs attention' }).getByRole('button', { name: /Claude/ })).toBeVisible();
	await expect.element(view.getByRole('list', { name: 'Chats in beta' })).not.toBeInTheDocument();
});

test('each placement covers the same Split Tabs in shortcut order and recovers each preference independently', () => {
	const groups = [{ tabs: ['a', 'file'], active: 'a' }, { tabs: ['b', 'tool'], active: 'tool' }];
	const chats: ChatSummary[] = ['a', 'b'].map((id) => ({ id, owner: { project: 'p' }, agent: 'claude-code', rig: 'Claude', status: 'done', created: 1 }));
	const { others } = arrange({ projects: [parent], tiles: new Map(), items: [], chats });
	const choices = ['top', 'rail', 'both'];
	const ids = groups.flatMap((group) => group.tabs);
	const key = (id: string) => tabKey('p', id);
	const chatIds = new Set(chats.map(({ id }) => id));
	const chatKey = 'stampede.tab-placement.chats';
	const otherKey = 'stampede.tab-placement.others';
	for (const chat of choices) for (const other of choices) {
		localStorage.setItem(chatKey, chat);
		localStorage.setItem(otherKey, other);
		loadSidebarPreferences();
		const { strip, rail } = projectPlacement();
		const top = groups.flatMap((group) => strip(group.tabs, chatIds));
		const { rows } = railRows('p', 'p', others, { ...rail, focused: 'p', groups, otherIds: () => [] });
		const choice = (id: string) => chatIds.has(id) ? chat : other;
		expect(top).toEqual(ids.filter((id) => choice(id) !== 'rail'));
		expect(rows.map((row) => row.identity)).toEqual(ids.filter((id) => choice(id) !== 'top').map(key));
		expect(new Set([...top.map(key), ...rows.map((row) => row.identity)])).toEqual(new Set(ids.map(key)));
	}
	localStorage.setItem(chatKey, 'invalid');
	localStorage.setItem(otherKey, 'rail');
	loadSidebarPreferences();
	expect(tabPlacement).toEqual({ chats: 'both', others: 'rail' });
	localStorage.setItem(chatKey, 'rail');
	localStorage.removeItem(otherKey);
	loadSidebarPreferences();
	expect(tabPlacement).toEqual({ chats: 'rail', others: 'top' });
	localStorage.removeItem(chatKey);
	loadSidebarPreferences();
});
