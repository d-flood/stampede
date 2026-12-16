import { tabOf, type Attention } from '#lib/attention.ts';
import type { ChatSummary, Epic, Project } from '#lib/device.svelte.ts';
import { DRAWER, ownerKey } from '#lib/owner.ts';
import type { Tile } from '#lib/projects.ts';

export type Status = 'working' | 'waiting' | 'background' | 'done';

export type Row = {
	key: string;
	tab: string;
	/** The Project that owns the Tab, a root Project or one of its worktrees, or else `DRAWER`. */
	projectId: string;
	/** The root Project the row is named for. */
	root: string;
	chat?: ChatSummary;
	item?: Attention;
	/** The worktree the Tab belongs to. */
	tile?: Tile;
	/** The Epic whose live Run the row shows. */
	run?: Epic;
};

/** One root Project's rows in Needs attention, or the Drawer's. */
export type Group = { projectId: string; rows: Row[] };

export type Zones = { attention: Group[]; others: Row[] };

export type Sources = {
	items: Attention[];
	chats: ChatSummary[];
	/** Root Projects in rail order. */
	projects: Project[];
	/** Worktree tiles per root Project, in tile order. */
	tiles: Map<string, Tile[]>;
	epics?: Record<string, Epic[]>;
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

export function arrange({ items, chats, projects, tiles, epics = {}, status }: Sources): Zones {
	const places = new Map<string, { root: string; slot: number; tile: Tile }>();
	for (const [root, list] of tiles) list.forEach((tile, index) => places.set(tile.id, { root, slot: index + 1, tile }));
	const place = (projectId: string) => places.get(projectId) ?? { root: projectId, slot: 0, tile: undefined };
	const rail = new Map(projects.map(({ id }, index) => [id, index]));
	const byId = new Map(chats.map((chat) => [chat.id, chat]));

	const groups = new Map<string, Row[]>();
	for (const item of items) {
		const projectId = item.projectId ?? DRAWER;
		const { root, tile } = place(projectId);
		const chat = 'chatId' in item ? byId.get(item.chatId) : undefined;
		const tab = tabOf(item);
		const key = 'chatId' in item && projectId !== DRAWER ? `attention:${tab}` : tab;
		groups.set(root, [...(groups.get(root) ?? []), { key, tab, projectId, root, chat, item, tile }]);
	}
	const attention = [...groups]
		.map(([projectId, rows]) => ({
			projectId,
			rows: rows.sort((a, b) => place(a.projectId).slot - place(b.projectId).slot || urgency(a.item!, b.item!)),
			first: rows.map(({ item }) => item!).reduce((first, item) => (urgency(item, first) < 0 ? item : first))
		}))
		.sort((a, b) => Number(a.projectId === DRAWER) - Number(b.projectId === DRAWER) || urgency(a.first, b.first) || (rail.get(a.projectId) ?? rail.size) - (rail.get(b.projectId) ?? rail.size))
		.map(({ projectId, rows }) => ({ projectId, rows }));

	const listed = new Map(items.map((item) => [tabOf(item), item]));
	const runs = projects.flatMap(({ id }) =>
		(epics[id] ?? [])
			.filter((epic) => epic.run && !epic.archived)
			.map((run) => {
				const tab = `epic:${id}:${run.slug}`;
				return { key: tab, tab, projectId: id, root: id, run };
			})
			.filter(({ tab }) => !listed.has(tab))
	);
	const order = { working: 0, background: 1, waiting: 2, done: 2 };
	const others = chats
		.filter(({ id, owner }) => owner !== DRAWER || !listed.has(id))
		.map((chat) => ({ tab: chat.id, projectId: ownerKey(chat), chat, ...place(ownerKey(chat)) }))
		.sort((a, b) => order[status(a.chat)] - order[status(b.chat)] || (b.chat.statusSince ?? 0) - (a.chat.statusSince ?? 0))
		.map(({ tab, projectId, root, chat, tile }) => ({ key: tab, tab, projectId, root, chat, tile, item: listed.get(tab) }));
	return { attention, others: [...runs, ...others] };
}

export function steady(held: Zones, live: Zones): Zones {
	const rows = new Map([...live.attention.flatMap((group) => group.rows), ...live.others].map((row) => [row.key, row]));
	const placed = new Set([...held.attention.flatMap((group) => group.rows), ...held.others].map(({ key }) => key));
	const keep = (list: Row[] = [], fresh: Row[] = []) => [
		...list.flatMap(({ key, tab }) => {
			const row = rows.get(key);
			if (row) return row;
			// Opening a Peek can clear attention. Keep its anchor until release.
			const nested = rows.get(tab);
			return nested ? { ...nested, key } : [];
		}),
		...fresh.filter(({ key }) => !placed.has(key))
	];
	const before = new Map(held.attention.map((group) => [group.projectId, group.rows]));
	const after = new Map(live.attention.map((group) => [group.projectId, group.rows]));
	const attention = [...new Set([...before.keys(), ...after.keys()])]
		.map((projectId) => ({ projectId, rows: keep(before.get(projectId), after.get(projectId)) }))
		.filter(({ rows }) => rows.length);
	return { attention, others: keep(held.others, live.others) };
}
