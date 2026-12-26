import type { Attention, Chat, Epic, Project, Status } from '#lib/device.svelte.ts';
import { assistantKey } from '#lib/owner.ts';
import type { Tile } from '#lib/projects.ts';
import { arrange, nextAttention, railRows, steady } from '#lib/shell/attention-list.ts';
import { tabKey } from '#lib/tabs.ts';
import { expect, test } from 'vitest';

const chat = (id: string, projectId: string, status: Status, rest: Partial<Chat> = {}) => ({ id, owner: { project: projectId }, rig: 'Fake Claude', agent: 'claude-code', status, created: 1, ...rest }) as Chat;
const epic = (slug: string, rest: Partial<Epic> = {}) => ({ slug, archived: false, tickets: [], run: {}, ...rest }) as Epic;

test('the Attention list groups the feed by root Project and keeps all open Chats under their Projects and worktrees', () => {
	const projects: Project[] = [{ id: 'b', path: '/b' }, { id: 'a', path: '/a' }];
	const tiles = new Map<string, Tile[]>([['a', [{ id: 'a1', mark: '1' }, { id: 'a2', mark: '2' }]]]);
	const items: Attention[] = [
		{ projectId: 'a1', chatId: 'c8', label: 'Fake Claude', status: 'done', since: 1 },
		{ projectId: 'a1', chatId: 'newer', label: 'Fake Claude', status: 'waiting', since: 20 },
		{ projectId: 'a1', chatId: 'legacy', label: 'Fake Claude', status: 'waiting' },
		{ projectId: 'a1', chatId: 'oldest', label: 'Fake Claude', status: 'waiting', since: 10 },
		{ projectId: 'a1', chatId: 'legacy2', label: 'Fake Claude', status: 'waiting' },
		{ projectId: 'b', epic: 'search', label: 'Epic search', status: 'done' },
		{ projectId: 'a2', terminalId: 'setup', label: 'Setup', status: 'waiting', failed: true, since: 30 },
		{ projectId: 'a2', chatId: 'unknown', label: 'Fake Claude', status: 'waiting' },
		{ projectId: 'a', chatId: 'c10', label: 'Fake Claude', status: 'waiting' }
	];
	const chats = [
		chat('c1', 'a', 'working', { created: 3, statusSince: 5 }),
		chat('c2', 'a2', 'working', { created: 2, statusSince: 9 }),
		chat('c3', 'a1', 'done', { statusSince: 3 }),
		chat('c4', 'a2', 'done', { background: true, statusSince: 2 }),
		chat('c5', 'a1', 'working', { statusSince: 7 }),
		chat('c6', 'b', 'done', { statusSince: 8 }),
		chat('c7', 'b', 'done', { dormant: true }),
		chat('c8', 'a1', 'done'),
		chat('c10', 'a', 'waiting')
	];
	const epics = { a: [epic('tiles'), epic('old', { archived: true }), epic('idle', { run: undefined })], b: [epic('search')] };
	const sources = { items, chats, projects, tiles, epics, shown: tabKey('b', 'c6') };
	const zones = arrange(sources);
	expect(nextAttention(sources)?.tab).toBe('oldest');
	expect(nextAttention({ ...sources, shown: tabKey('a1', 'oldest') })?.tab).toBe('newer');
	expect(nextAttention({ ...sources, shown: tabKey('b', 'epic:b:search') })?.tab).toBe('oldest');
	expect(zones.attention.map((group) => [group.projectId, group.rows.map(({ tab }) => tab)])).toEqual([
		['a', ['c10', 'oldest', 'newer', 'legacy', 'legacy2', 'c8', 'setup', 'unknown']],
		['b', ['epic:b:search']]
	]);
	expect(zones.attention[0].rows.find(({ tab }) => tab === 'setup')).toMatchObject({ root: 'a', tile: { id: 'a2', mark: '2' } });
	const order = ['c10', 'c3', 'c4', 'c5', 'c6', 'c7', 'c8', 'c2', 'c1', 'epic:a:tiles'];
	expect(zones.others.map(({ tab }) => tab)).toEqual(order);
	const reconnected = chats.toReversed().map((chat) => ({ ...chat, status: 'done' as const, statusSince: 100 }));
	expect(arrange({ ...sources, chats: reconnected }).others.map(({ tab }) => tab)).toEqual(order);
	expect(zones.others.find(({ tab }) => tab === 'c2')).toMatchObject({ root: 'a', tile: { id: 'a2', mark: '2' } });
});

test('a held Attention list keeps its rows in place and still shows Chats it lacked', () => {
	const projects: Project[] = [{ id: 'a', path: '/a' }, { id: 'b', path: '/b' }];
	const sources = { projects, tiles: new Map() };
	const held = arrange({ ...sources, items: [], chats: [chat('c1', 'a', 'working'), chat('c2', 'a', 'done')] });
	const live = arrange({
		...sources,
		items: [{ projectId: 'a', chatId: 'c1', label: 'Fake Claude', status: 'done' }, { projectId: 'b', chatId: 'c3', label: 'Fake Claude', status: 'done' }],
		chats: [chat('c1', 'a', 'done'), chat('c2', 'a', 'done'), chat('c3', 'b', 'done'), chat('c4', 'a', 'working')]
	});
	const zones = steady(held, live);
	expect(zones.attention.map((group) => [group.projectId, group.rows.map(({ tab }) => tab)])).toEqual([['a', ['c1']], ['b', ['c3']]]);
	expect(zones.others.map(({ tab }) => tab)).toEqual(['c1', 'c2', 'c3', 'c4']);
});

test('a live Run shares the Epic tab position, stays out of counts and survives Top only', () => {
	const id = 'epic:a:tiles';
	const { others } = arrange({
		items: [{ projectId: 'a', epic: 'tiles', status: 'waiting', label: 'Paused' }],
		chats: [], projects: [{ id: 'a', path: '/a' }], tiles: new Map(), epics: { a: [epic('tiles')] }, includeWaitingRuns: true
	});
	const layout = { focused: 'a', groups: [{ tabs: ['file'] }, { tabs: [id], active: id }], chats: false, others: true, otherIds: () => [id, 'file'] };
	const focused = railRows('a', 'a', others, layout);
	expect(focused.map((row) => row.tab)).toEqual(['file', id]);
	expect(focused[1]).toMatchObject({ side: 'right', active: true, open: true, run: { slug: 'tiles' } });
	const background = railRows('a', 'a', others, { ...layout, focused: 'b' });
	expect(background.map((row) => row.tab)).toEqual([id, 'file']);
	const top = railRows('a', 'a', others, { ...layout, others: false });
	expect(top.map((row) => row.tab)).toEqual([id]);
	expect(top[0].run?.slug).toBe('tiles');
});

test('what an Automation could not deliver is listed by its owner and Occurrence without an open Tab', () => {
	const held = { status: 'waiting', failed: true, automationId: 'briefing' } as const;
	const items: Attention[] = [
		{ ...held, projectId: 'a', occurrence: 4, label: 'Briefing', since: 2 },
		{ ...held, projectId: 'a', occurrence: 9, label: 'Briefing', since: 3 },
		{ ...held, automationId: 'lights', assistantId: 'home', occurrence: 5, label: 'Lights', since: 1 }
	];
	const sources = { items, chats: [], projects: [{ id: 'a', path: '/a' }], tiles: new Map<string, Tile[]>() };
	expect(arrange(sources).attention.map((group) => [group.projectId, group.rows.map(({ tab }) => tab)])).toEqual([
		['a', ['automation:briefing:4', 'automation:briefing:9']],
		[assistantKey('home'), ['automation:lights:5']]
	]);
	expect(nextAttention(sources)?.tab).toBe('automation:lights:5');
});
