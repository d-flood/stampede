import ProjectRow from '#lib/shell/ProjectRow.svelte';
import type { Project } from '#lib/device.svelte.ts';
import { labels, worktrees } from '#lib/projects.ts';
import Rail from '#lib/shell/Rail.svelte';
import { loadSidebarPreferences, projectRail } from '#lib/sidebar.svelte.ts';
import { expect, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';
import { userEvent } from 'vitest/browser';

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
