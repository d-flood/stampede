import { claimDeviceId, deviceId, earlyLayout, type Chat, type Terminal } from '#lib/device.svelte.ts';
import { OpenBrowser } from '#lib/browser.svelte.ts';
import { OpenCanvas } from '#lib/canvas.svelte.ts';
import { OpenEpic } from '#lib/epics.svelte.ts';
import { OpenSite } from '#lib/site.svelte.ts';
import { OpenConfig, OpenDiff, OpenFile, OpenChanges, type Against, type Arrangement, type Layout as DiffMode, type Reviewing, type Selection } from '#lib/files.svelte.ts';
import { isDocumentTheme, type DocumentTheme } from '#lib/markdown-editor/document-themes.ts';
import type { Section } from '#lib/shell/Sidebar.svelte';
import { grouped, type Split, type TabGroup } from '#lib/split.ts';

export type TabRef =
	| { kind: 'browser'; id: string; url: string }
	| { kind: 'canvas'; canvas: string }
	| { kind: 'site'; path: string }
	| { kind: 'terminal'; id: string }
	| { kind: 'chat'; id: string }
	| { kind: 'epic'; slug: string }
	| { kind: 'file'; path: string }
	| { kind: 'config' }
	| { kind: 'diff'; path: string; against: Exclude<Against, 'disk'>; from?: string };

export type MarkdownMode = 'source' | 'live' | 'preview';

type Half = { tabs: TabRef[]; active: TabRef | null };

export type SplitState = { left: Half; right: Half; ratio: number };

export type Layout = {
	focusedProject: string | null;
	projects: Record<string, { tabs: TabRef[]; active: TabRef | null; split: SplitState | null }>;
	sidebar: { open: boolean; section: Section };
	rail?: { open: boolean; folded?: string[] };
	diffModes: Record<string, DiffMode>;
	markdownMode: MarkdownMode;
	documentTheme?: DocumentTheme;
	compare: Record<string, Selection | Reviewing>;
	arrangements?: Record<string, Arrangement>;
};

export type Workspace = {
	chosen?: string;
	terminals: Record<string, Terminal[]>;
	chats: Record<string, Chat[]>;
	files: Record<string, OpenFile[]>;
	browsers: Record<string, OpenBrowser[]>;
	canvases: Record<string, OpenCanvas[]>;
	sites: Record<string, OpenSite[]>;
	epics: Record<string, OpenEpic[]>;
	chosenTabs: Record<string, string>;
	splits: Record<string, Split>;
	sidebar: Layout['sidebar'];
	rail?: Layout['rail'];
	markdownMode: MarkdownMode;
	documentTheme: DocumentTheme;
	compare: Record<string, Selection | Reviewing>;
	arrangements: Record<string, Arrangement>;
};

let saved: Layout | null = null;
let sent: string | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;

function url(path: string) {
	return `/api/devices/${deviceId()}/${path}`;
}

export async function loadLayout() {
	await claimDeviceId();
	const response = await (earlyLayout() ?? fetch(url('layout')));
	saved = response.ok ? await response.json() : null;
}

export function saveLayout(layout: Layout) {
	clearTimeout(timer);
	timer = setTimeout(() => putLayout(layout), 500);
}

export async function putLayout(layout: Layout) {
	clearTimeout(timer);
	const body = JSON.stringify(layout);
	if (body === sent) return;
	sent = body;
	const response = await fetch(url('layout'), { method: 'PUT', body }).catch(() => undefined);
	if (!response?.ok && sent === body) sent = undefined;
}

export function sendClosing(layout: Layout) {
	clearTimeout(timer);
	sent = undefined;
	navigator.sendBeacon(url('closing'), JSON.stringify(layout));
}

function ref(file: OpenFile): TabRef | null {
	if (file instanceof OpenConfig) return { kind: 'config' };
	if (file instanceof OpenChanges) return null;
	if (!(file instanceof OpenDiff)) return { kind: 'file', path: file.path };
	if (file.against === 'disk') return null;
	return { kind: 'diff', path: file.path, against: file.against, from: file.from };
}

function reopen(projectId: string, ref: TabRef): OpenFile | undefined {
	switch (ref.kind) {
		case 'file':
			return new OpenFile(projectId, ref.path);
		case 'config':
			return new OpenConfig(projectId);
		case 'diff':
			return new OpenDiff(projectId, ref.path, ref.against, ref.from);
	}
}

export function capture(workspace: Workspace): Layout {
	const projectIds = new Set([
		...Object.keys(workspace.files),
		...Object.keys(workspace.browsers),
		...Object.keys(workspace.canvases),
		...Object.keys(workspace.sites),
		...Object.keys(workspace.epics),
		...Object.keys(workspace.chosenTabs),
		...Object.keys(workspace.splits)
	]);
	const projects: Layout['projects'] = {};
	const diffModes: Layout['diffModes'] = {};
	for (const projectId of projectIds) {
		const files = workspace.files[projectId] ?? [];
		const terminals = workspace.terminals[projectId] ?? [];
		const chats = workspace.chats[projectId] ?? [];
		const browsers = workspace.browsers[projectId] ?? [];
		const canvases = workspace.canvases[projectId] ?? [];
		const sites = workspace.sites[projectId] ?? [];
		const epics = workspace.epics[projectId] ?? [];
		const find = (id: string): TabRef | null => {
			const browser = browsers.find((browser) => browser.id === id);
			if (browser) return { kind: 'browser', id, url: browser.url };
			const canvas = canvases.find((canvas) => canvas.id === id);
			if (canvas) return { kind: 'canvas', canvas: canvas.canvas };
			const site = sites.find((site) => site.id === id);
			if (site) return { kind: 'site', path: site.path };
			const epic = epics.find((epic) => epic.id === id);
			if (epic) return { kind: 'epic', slug: epic.slug };
			const file = files.find((file) => file.id === id);
			if (file) return ref(file);
			return chats.some((chat) => chat.id === id) ? { kind: 'chat', id } : { kind: 'terminal', id };
		};
		const chat = (id: string) => chats.some((chat) => chat.id === id);
		const half = ({ tabs, active }: TabGroup): Half => ({
			tabs: grouped(tabs, chat).flatMap((id) => find(id) ?? []),
			active: active ? find(active) : null
		});
		const active = workspace.chosenTabs[projectId];
		const split = workspace.splits[projectId];
		projects[projectId] = {
			tabs: [
				...chats.map(({ id }): TabRef => ({ kind: 'chat', id })),
				...terminals.map(({ id }): TabRef => ({ kind: 'terminal', id })),
				...browsers.map(({ id, url }): TabRef => ({ kind: 'browser', id, url })),
				...canvases.map(({ canvas }): TabRef => ({ kind: 'canvas', canvas })),
				...sites.map(({ path }): TabRef => ({ kind: 'site', path })),
				...epics.map(({ slug }): TabRef => ({ kind: 'epic', slug })),
				...files.flatMap((file) => ref(file) ?? [])
			],
			active: active ? find(active) : null,
			split: split ? { left: half(split.left), right: half(split.right), ratio: split.ratio } : null
		};
		for (const file of files) if (file instanceof OpenDiff) diffModes[file.id] = file.layout;
	}
	return { focusedProject: workspace.chosen ?? null, projects, sidebar: workspace.sidebar, rail: workspace.rail, diffModes, markdownMode: workspace.markdownMode, documentTheme: workspace.documentTheme, compare: workspace.compare, arrangements: workspace.arrangements };
}

export function restore() {
	const files: Workspace['files'] = {};
	const browsers: Workspace['browsers'] = {};
	const canvases: Workspace['canvases'] = {};
	const sites: Workspace['sites'] = {};
	const epics: Workspace['epics'] = {};
	const chosenTabs: Workspace['chosenTabs'] = {};
	const splits: Workspace['splits'] = {};
	for (const [projectId, project] of Object.entries(saved?.projects ?? {})) {
		const id = (ref: TabRef) => {
			if (ref.kind === 'terminal' || ref.kind === 'chat' || ref.kind === 'browser') return ref.id;
			if (ref.kind === 'epic') return new OpenEpic(projectId, ref.slug).id;
			if (ref.kind === 'canvas') return new OpenCanvas(projectId, ref.canvas).id;
			if (ref.kind === 'site') return new OpenSite(projectId, ref.path).id;
			return reopen(projectId, ref)!.id;
		};
		const half = ({ tabs, active }: Half): TabGroup => ({ tabs: tabs.map(id), active: active ? id(active) : undefined });
		files[projectId] = project.tabs.flatMap((ref) => reopen(projectId, ref) ?? []);
		browsers[projectId] = project.tabs.flatMap((ref) => {
			if (ref.kind !== 'browser') return [];
			const browser = new OpenBrowser(projectId, ref.id);
			browser.url = ref.url;
			return [browser];
		});
		canvases[projectId] = project.tabs.flatMap((ref) => (ref.kind === 'canvas' ? [new OpenCanvas(projectId, ref.canvas)] : []));
		sites[projectId] = project.tabs.flatMap((ref) => (ref.kind === 'site' ? [new OpenSite(projectId, ref.path)] : []));
		epics[projectId] = project.tabs.flatMap((ref) => (ref.kind === 'epic' ? [new OpenEpic(projectId, ref.slug)] : []));
		for (const file of files[projectId]) {
			if (file instanceof OpenDiff) file.layout = saved?.diffModes[file.id] ?? file.layout;
		}
		if (project.active) chosenTabs[projectId] = id(project.active);
		if (project.split) {
			const { left, right, ratio } = project.split;
			splits[projectId] = { left: half(left), right: half(right), ratio };
		}
	}
	return {
		chosen: saved?.focusedProject ?? undefined,
		files,
		browsers,
		canvases,
		sites,
		epics,
		chosenTabs,
		splits,
		sidebar: saved?.sidebar,
		rail: saved?.rail,
		markdownMode: saved?.markdownMode ?? 'live',
		documentTheme: isDocumentTheme(saved?.documentTheme) ? saved.documentTheme : 'plain',
		compare: saved?.compare ?? {},
		arrangements: saved?.arrangements ?? {}
	};
}
