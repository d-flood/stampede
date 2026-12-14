import { ago, logos } from '#lib/chat/sessions.ts';
import { effortChoice, runsOn, type Rig } from '#lib/config.svelte.ts';
import type { Session } from '#lib/device.svelte.ts';
import { supports } from '#lib/host-features.ts';
import { hostInfo } from '#lib/host-info.svelte.ts';
import type { Component } from 'svelte';
import FilePlus from '~icons/ph/file-plus';
import FolderOpen from '~icons/ph/folder-open';
import Globe from '~icons/ph/globe';
import MagnifyingGlass from '~icons/ph/magnifying-glass';
import TerminalWindow from '~icons/ph/terminal-window';

export const RECENT = 5;

export type TabItem = { label: string; icon?: Component; hint?: string; shortcut?: string; onselect: () => void };
export type RigItem = TabItem & { rig: Rig; model: string };
export type TabItems = { rigs: RigItem[]; tools: TabItem[]; sessions: TabItem[]; search: TabItem };
export type DrawerItems = Pick<TabItems, 'rigs' | 'tools'>;

type Actions = {
	launch(rig: Rig): void;
	terminal(): void;
	browser(): void;
	files(): void;
	document(): void;
	reopen(session: Session): void;
	search(): void;
};

function rigItems(rigs: Rig[], launch: (rig: Rig) => void, host?: string) {
	return rigs.map((rig, index): RigItem => ({
		rig,
		label: rig.name,
		icon: logos[rig.agent],
		shortcut: index < 9 ? `Ctrl+Shift+${index + 1}` : undefined,
		model: [rig.model, rig.effort && effortChoice(rig.agent, rig.effort).label].filter(Boolean).join(', '),
		onselect: () => launch(rig)
	})).filter(({ rig }) => runsOn(host, rig.agent));
}

const terminal = (onselect: () => void): TabItem => ({ label: 'Terminal', shortcut: 'Ctrl+Shift+T', icon: TerminalWindow, onselect });

export function tabItems(rigs: Rig[], sessions: Session[], actions: Actions, host?: string): TabItems {
	const recent = sessions.slice(0, RECENT);
	const info = hostInfo(host);
	return {
		rigs: rigItems(rigs, actions.launch, host),
		tools: [
			...(supports(info, 'terminals') ? [terminal(actions.terminal)] : []),
			...(supports(info, 'dev-browser') ? [{ label: 'Browser', icon: Globe, onselect: actions.browser }] : []),
			{ label: 'Open file', shortcut: 'Ctrl+Shift+O', icon: FolderOpen, onselect: actions.files },
			{ label: 'New document', icon: FilePlus, onselect: actions.document }
		],
		sessions: recent.map((session) => ({ label: session.title, icon: logos[session.key.agent], hint: ago(session.updatedAt), onselect: () => actions.reopen(session) })),
		search: { label: 'Search sessions…', icon: MagnifyingGlass, onselect: actions.search }
	};
}

export function menuItems({ rigs, tools, sessions, search }: TabItems) {
	return [
		...(rigs.length ? [{ heading: 'Rigs', items: rigs }] : []),
		{ heading: 'Open', items: tools },
		{ heading: 'Sessions', items: [...sessions, search] }
	];
}

/** A new Drawer Tab: a Chat from any Rig, or a Terminal where the Home Host offers them. */
export function drawerItems(rigs: Rig[], actions: Pick<Actions, 'launch' | 'terminal'>): DrawerItems {
	return { rigs: rigItems(rigs, actions.launch), tools: supports(hostInfo(), 'terminals') ? [terminal(actions.terminal)] : [] };
}

export function drawerMenu({ rigs, tools }: DrawerItems) {
	const plain = ({ label, icon, onselect }: TabItem) => ({ label, icon, onselect });
	return [...(rigs.length ? [{ heading: 'Rigs', items: rigs.map(plain) }] : []), ...(tools.length ? [{ heading: 'Open', items: tools.map(plain) }] : [])];
}
