import { tabOf, type Attention } from '#lib/attention.ts';
import type { ChatSummary, Project } from '#lib/device.svelte.ts';
import type { Tile } from '#lib/projects.ts';

export type Status = 'working' | 'waiting' | 'background' | 'done';

export type Row = {
	tab: string;
	/** The Project that owns the Tab: a root Project or one of its worktrees. */
	projectId: string;
	chat?: ChatSummary;
	/** The feed item, for a row in Needs attention. */
	item?: Attention;
	/** The worktree the Tab belongs to. */
	tile?: Tile;
};

/** One root Project's rows; `folded` holds those behind its "N more" row. */
export type Group = { projectId: string; rows: Row[]; folded: string[] };

export function visibleRows(group: Group, expanded: boolean): Row[] {
	if (expanded || !group.folded.length) return group.rows;
	const folded = new Set(group.folded);
	return group.rows.filter((row) => !folded.has(row.tab));
}

export type Zones = { attention: Group[]; others: Group[] };

export type Sources = {
	items: Attention[];
	chats: ChatSummary[];
	/** Root Projects in rail order. */
	projects: Project[];
	/** Worktree tiles per root Project, in tile order. */
	tiles: Map<string, Tile[]>;
	status(chat: ChatSummary): Status;
	shown?: string;
};

function urgency(a: Attention, b: Attention): number {
	return Number(a.status === 'done') - Number(b.status === 'done') ||
		(a.since ?? Infinity) - (b.since ?? Infinity);
}

export function nextAttention(sources: Sources): Row | undefined {
	const rows = arrange(sources).attention.flatMap((group) => group.rows).sort((a, b) => urgency(a.item!, b.item!));
	return rows[(rows.findIndex((row) => row.tab === sources.shown) + 1) % rows.length];
}

export function arrange({ items, chats, projects, tiles, status, shown }: Sources): Zones {
	const places = new Map<string, { root: string; slot: number; tile: Tile }>();
	for (const [root, list] of tiles) list.forEach((tile, index) => places.set(tile.id, { root, slot: index + 1, tile }));
	const place = (projectId: string) => places.get(projectId) ?? { root: projectId, slot: 0, tile: undefined };
	const rail = new Map(projects.map(({ id }, index) => [id, index]));
	const byId = new Map(chats.map((chat) => [chat.id, chat]));

	function group(rows: Row[], compare: (a: Row, b: Row) => number): Group[] {
		const groups = new Map<string, Row[]>();
		for (const row of rows) {
			const { root } = place(row.projectId);
			groups.set(root, [...(groups.get(root) ?? []), row]);
		}
		return [...groups]
			.sort(([a], [b]) => (rail.get(a) ?? rail.size) - (rail.get(b) ?? rail.size))
			.map(([projectId, rows]) => ({ projectId, rows: rows.sort((a, b) => place(a.projectId).slot - place(b.projectId).slot || compare(a, b)), folded: [] }));
	}

	const attention = group(
		items.map((item) => {
			const chat = 'chatId' in item ? byId.get(item.chatId) : undefined;
			return { tab: tabOf(item), projectId: item.projectId, chat, item, tile: place(item.projectId).tile };
		}),
		(a, b) => urgency(a.item!, b.item!)
	);
	const listed = new Set(items.flatMap((item) => ('chatId' in item ? [item.chatId] : [])));
	const order = { working: 0, background: 1, waiting: 2, done: 2 };
	const others = group(
		chats.filter(({ id }) => !listed.has(id)).map((chat) => ({ tab: chat.id, projectId: chat.projectId, chat, tile: place(chat.projectId).tile })),
		(a, b) => order[status(a.chat!)] - order[status(b.chat!)]
	).map((group) => {
		const folds = (row: Row) => row.tab !== shown && (!!row.chat!.dormant || status(row.chat!) === 'done');
		return { ...group, folded: group.rows.filter(folds).map(({ tab }) => tab) };
	});
	return { attention, others };
}

/** Keeps `held`'s placement of every row, with `live`'s data where it still lists the row, and holds back rows `held` lacks. */
export function steady(held: Zones, live: Zones): Zones {
	const rows = new Map([...live.attention, ...live.others].flatMap((group) => group.rows).map((row) => [row.tab, row]));
	const keep = (list: Row[]) => list.map((row) => rows.get(row.tab) ?? row);
	const zone = (groups: Group[]) => groups.map((group) => ({ ...group, rows: keep(group.rows) }));
	return { attention: zone(held.attention), others: zone(held.others) };
}
