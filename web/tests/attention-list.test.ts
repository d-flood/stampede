import type { Attention, Chat, Project, Status } from '#lib/device.svelte.ts';
import type { Tile } from '#lib/projects.ts';
import { arrange, nextAttention, visibleRows, type Group } from '#lib/shell/attention-list.ts';
import { expect, test } from 'vitest';

const chat = (id: string, projectId: string, status: Status, rest: Partial<Chat> = {}) => ({ id, projectId, rig: 'Fake Claude', agent: 'claude-code', status, ...rest }) as Chat;
const tabs = (groups: Group[]) => groups.map((group) => [group.projectId, visibleRows(group, false).map(({ tab }) => tab), group.folded]);

test('the Attention list puts the feed above every other Chat, groups by root Project in rail order, and keeps worktrees together', () => {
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
		chat('c1', 'a', 'working'),
		chat('c2', 'a2', 'working'),
		chat('c3', 'a1', 'done'),
		chat('c4', 'a2', 'done', { background: true }),
		chat('c5', 'a1', 'working'),
		chat('c6', 'b', 'done'),
		chat('c7', 'b', 'done', { dormant: true }),
		chat('c8', 'a1', 'done'),
		chat('c10', 'a', 'waiting')
	];
	const status = (chat: Chat) => (chat.background ? 'background' : chat.status);
	const sources = { items, chats, projects, tiles, status, shown: 'c6' };
	const zones = arrange(sources);
	expect(nextAttention(sources)?.tab).toBe('oldest');
	expect(nextAttention({ ...sources, shown: 'oldest' })?.tab).toBe('newer');
	expect(nextAttention({ ...sources, shown: 'epic:b:search' })?.tab).toBe('oldest');
	expect(tabs(zones.attention)).toEqual([
		['b', ['epic:b:search'], []],
		['a', ['c10', 'oldest', 'newer', 'legacy', 'legacy2', 'c8', 'setup', 'unknown'], []]
	]);
	expect(zones.attention[1].rows.find(({ tab }) => tab === 'setup')?.tile).toEqual({ id: 'a2', mark: '2' });
	expect(tabs(zones.others)).toEqual([
		['b', ['c6'], ['c7']],
		['a', ['c1', 'c5', 'c2', 'c4'], ['c3']]
	]);
	expect(visibleRows(zones.others[1], true).map(({ tab }) => tab)).toEqual(['c1', 'c5', 'c3', 'c2', 'c4']);
});
