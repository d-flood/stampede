import { ago, logos } from '#lib/chat/sessions.ts';
import { runsOn, type Rig } from '#lib/config.svelte.ts';
import type { Session } from '#lib/device.svelte.ts';
import { supports } from '#lib/host-features.ts';
import { hostInfo } from '#lib/host-info.svelte.ts';
import type { Component } from 'svelte';
import FileCode from '~icons/ph/file-code';
import Globe from '~icons/ph/globe';
import MagnifyingGlass from '~icons/ph/magnifying-glass';
import TerminalWindow from '~icons/ph/terminal-window';

export const RECENT = 5;

export type TabItem = { label: string; icon?: Component; hint?: string; shortcut?: string; onselect: () => void };
export type RigItem = TabItem & { rig: Rig; model: string };
export type TabItems = { rigs: RigItem[]; tools: TabItem[]; sessions: TabItem[]; search: TabItem };

type Actions = {
	launch(rig: Rig): void;
	terminal(): void;
	browser(): void;
	files(): void;
	reopen(session: Session): void;
	search(): void;
};

export function tabItems(rigs: Rig[], sessions: Session[], actions: Actions, host?: string): TabItems {
	const recent = sessions.slice(0, RECENT);
	const info = hostInfo(host);
	return {
		rigs: rigs.map((rig, index): RigItem => ({
			rig,
			label: rig.name,
			icon: logos[rig.agent],
			shortcut: index < 9 ? `Ctrl+Shift+${index + 1}` : undefined,
			model: [rig.model, rig.effort].filter(Boolean).join(', '),
			onselect: () => actions.launch(rig)
		})).filter(({ rig }) => runsOn(host, rig.agent)),
		tools: [
			...(supports(info, 'terminals') ? [{ label: 'Terminal', shortcut: 'Ctrl+Shift+T', icon: TerminalWindow, onselect: actions.terminal }] : []),
			...(supports(info, 'dev-browser') ? [{ label: 'Browser', icon: Globe, onselect: actions.browser }] : []),
			{ label: 'Open file', shortcut: 'Ctrl+Shift+O', icon: FileCode, onselect: actions.files }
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
export function drawerItems(rigs: Rig[], actions: Pick<Actions, 'launch' | 'terminal'>) {
	const launchers = rigs.map((rig) => ({ label: rig.name, icon: logos[rig.agent], onselect: () => actions.launch(rig) }));
	const terminal = supports(hostInfo(), 'terminals') ? [{ label: 'Terminal', icon: TerminalWindow, onselect: actions.terminal }] : [];
	return [...(launchers.length ? [{ heading: 'Rigs', items: launchers }] : []), ...(terminal.length ? [{ heading: 'Open', items: terminal }] : [])];
}
