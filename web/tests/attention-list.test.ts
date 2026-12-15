import type { Attention, Chat, Epic, Project, Status } from '#lib/device.svelte.ts';
import type { Tile } from '#lib/projects.ts';
import { arrange, nextAttention, steady } from '#lib/shell/attention-list.ts';
import { expect, test } from 'vitest';

const chat = (id: string, projectId: string, status: Status, rest: Partial<Chat> = {}) => ({ id, owner: { project: projectId }, rig: 'Fake Claude', agent: 'claude-code', status, ...rest }) as Chat;
const epic = (slug: string, rest: Partial<Epic> = {}) => ({ slug, archived: false, tickets: [], run: {}, ...rest }) as Epic;

test('the Attention list groups the feed by root Project with the most urgent first and keeps worktrees together, then lists live Runs and every other Chat newest first', () => {
	const projects: Project[] = [{ id: 'b', path: '/b' }, { id: 'a', path: '/a' }];
	const tiles = new Map<string, Tile[]>([['a', [{ id: 'a1', mark: '1' }, { id: 'a2', mark: '2' }]]]);
	const items: Attention[] = [
		{ projectId: 'a1', chatId: 'c8', label: 'Fake Claude', status: 'done', since: 1 },
		{ projectId: 'a1', chatId: 'newer', label: 'Fake Claude', status: 'waiting', since: 20 },
		{ projectId: 'a1', chatId: 'legacy', label: 'Fake Claude', status: 'waiting' },
		{ projectId: 'a1', chatId: 'oldest', label: 'Fake Claude', status: 'waiting', since: 10 },
		{ projectId: 'a1', chatId: 'legacy2', label: 'Fake Claude', status: 'waiting' },
		{ projectId: 'b', epic: 'search', label: 'Epic search', status: 'done' },
		{ projectId: 'a2', terminalId: 'setup', label: 'Cloud Setup', status: 'waiting', failed: true, since: 30 },
		{ projectId: 'a2', chatId: 'unknown', label: 'Fake Claude', status: 'waiting' },
		{ projectId: 'a', chatId: 'c10', label: 'Fake Claude', status: 'waiting' }
	];
	const chats = [
		chat('c1', 'a', 'working', { statusSince: 5 }),
		chat('c2', 'a2', 'working', { statusSince: 9 }),
		chat('c3', 'a1', 'done', { statusSince: 3 }),
		chat('c4', 'a2', 'done', { background: true, statusSince: 2 }),
		chat('c5', 'a1', 'working', { statusSince: 7 }),
		chat('c6', 'b', 'done', { statusSince: 8 }),
		chat('c7', 'b', 'done', { dormant: true }),
		chat('c8', 'a1', 'done'),
		chat('c10', 'a', 'waiting')
	];
	const epics = { a: [epic('tiles'), epic('old', { archived: true }), epic('idle', { run: undefined })], b: [epic('search')] };
	const status = (chat: Chat) => (chat.background ? 'background' : chat.status);
	const sources = { items, chats, projects, tiles, epics, status, shown: 'c6' };
	const zones = arrange(sources);
	expect(nextAttention(sources)?.tab).toBe('oldest');
	expect(nextAttention({ ...sources, shown: 'oldest' })?.tab).toBe('newer');
	expect(nextAttention({ ...sources, shown: 'epic:b:search' })?.tab).toBe('oldest');
	expect(zones.attention.map((group) => [group.projectId, group.rows.map(({ tab }) => tab)])).toEqual([
		['a', ['c10', 'oldest', 'newer', 'legacy', 'legacy2', 'c8', 'setup', 'unknown']],
		['b', ['epic:b:search']]
	]);
	expect(zones.attention[0].rows.find(({ tab }) => tab === 'setup')).toMatchObject({ root: 'a', tile: { id: 'a2', mark: '2' } });
	expect(zones.others.map(({ tab }) => tab)).toEqual(['epic:a:tiles', 'c2', 'c5', 'c1', 'c4', 'c6', 'c3', 'c7']);
	expect(zones.others.find(({ tab }) => tab === 'c2')).toMatchObject({ root: 'a', tile: { id: 'a2', mark: '2' } });
});

test('a held Attention list keeps its rows in place and still shows Chats it lacked', () => {
	const projects: Project[] = [{ id: 'a', path: '/a' }, { id: 'b', path: '/b' }];
	const sources = { projects, tiles: new Map(), status: (chat: Chat) => chat.status };
	const held = arrange({ ...sources, items: [], chats: [chat('c1', 'a', 'working'), chat('c2', 'a', 'done')] });
	const live = arrange({
		...sources,
		items: [{ projectId: 'a', chatId: 'c1', label: 'Fake Claude', status: 'done' }, { projectId: 'b', chatId: 'c3', label: 'Fake Claude', status: 'done' }],
		chats: [chat('c1', 'a', 'done'), chat('c2', 'a', 'done'), chat('c3', 'b', 'done'), chat('c4', 'a', 'working')]
	});
	const zones = steady(held, live);
	expect(zones.attention.map((group) => [group.projectId, group.rows.map(({ tab }) => tab)])).toEqual([['b', ['c3']]]);
	expect(zones.others.map(({ tab }) => tab)).toEqual(['c1', 'c2', 'c4']);
});
