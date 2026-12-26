import { logos } from '#lib/chat/sessions.ts';
import { effortChoice, runsOn, type Rig } from '#lib/config.svelte.ts';
import { supports } from '#lib/host-features.ts';
import { hostInfo } from '#lib/host-info.svelte.ts';
import { terminalPromoted } from '#lib/terminal-launcher.svelte.ts';
import type { Component } from 'svelte';
import FilePlus from '~icons/ph/file-plus';
import FolderOpen from '~icons/ph/folder-open';
import Globe from '~icons/ph/globe';
import ClockCounterClockwise from '~icons/ph/clock-counter-clockwise';
import TerminalWindow from '~icons/ph/terminal-window';

export const RECENT = 5;

export type TabItem = { label: string; icon?: Component; hint?: string; shortcut?: string; onselect: () => void };
export type RigItem = TabItem & { rig: Rig; model: string };
export type TabItems = { rigs: RigItem[]; tools: TabItem[]; advanced: TabItem[]; history: TabItem };
export type DrawerItems = Pick<TabItems, 'rigs' | 'tools' | 'advanced'>;

type Actions = {
	launch(rig: Rig): void;
	terminal(): void;
	browser(): void;
	files(): void;
	document(): void;
	history(): void;
};

export function rigItems(rigs: Rig[], launch: (rig: Rig) => void) {
	return rigs.map((rig, index): RigItem => ({
		rig,
		label: rig.name,
		icon: logos[rig.agent],
		shortcut: index < 9 ? `Ctrl+Shift+${index + 1}` : undefined,
		model: [rig.model, rig.effort && effortChoice(rig.agent, rig.effort).label].filter(Boolean).join(', '),
		onselect: () => launch(rig)
	})).filter(({ rig }) => runsOn(rig.agent));
}

function terminal(onselect: () => void): Pick<TabItems, 'tools' | 'advanced'> {
	if (!supports(hostInfo(), 'terminals')) return { tools: [], advanced: [] };
	const item = { shortcut: 'Ctrl+Shift+T', icon: TerminalWindow, onselect };
	return terminalPromoted() ? { tools: [{ label: 'Terminal', ...item }], advanced: [] } : { tools: [], advanced: [{ label: 'New Terminal', ...item }] };
}

export function tabItems(rigs: Rig[], actions: Actions): TabItems {
	const { tools, advanced } = terminal(actions.terminal);
	return {
		rigs: rigItems(rigs, actions.launch),
		tools: [
			...tools,
			...(supports(hostInfo(), 'dev-browser') ? [{ label: 'Browser', icon: Globe, onselect: actions.browser }] : []),
			{ label: 'Open file', shortcut: 'Ctrl+Shift+O', icon: FolderOpen, onselect: actions.files },
			{ label: 'New document', icon: FilePlus, onselect: actions.document }
		],
		advanced,
		history: { label: 'History', icon: ClockCounterClockwise, onselect: actions.history }
	};
}

export function menuItems({ rigs, tools, advanced, history }: TabItems) {
	return [
		...(rigs.length ? [{ heading: 'Rigs', items: rigs }] : []),
		{ heading: 'Open', items: [...tools, history] },
		...(advanced.length ? [{ heading: 'Advanced', items: advanced }] : [])
	];
}

/** A new Drawer Tab: a Chat from any Rig, or a Terminal. */
export function drawerItems(rigs: Rig[], actions: Pick<Actions, 'launch' | 'terminal'>): DrawerItems {
	return { rigs: rigItems(rigs, actions.launch), ...terminal(actions.terminal) };
}

export function drawerMenu({ rigs, tools, advanced }: DrawerItems) {
	const plain = ({ label, icon, onselect }: TabItem) => ({ label, icon, onselect });
	return [
		{ heading: 'Rigs', items: rigs.map(plain) },
		{ heading: 'Open', items: tools.map(plain) },
		{ heading: 'Advanced', items: advanced.map(plain) }
	].filter(({ items }) => items.length);
}
