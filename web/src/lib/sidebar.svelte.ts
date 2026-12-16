import { MediaQuery } from 'svelte/reactivity';

export type SidebarSide = 'left' | 'right';

const key = 'stampede.sidebar-side';
const widthKey = 'stampede.sidebar-width';
const compactKey = 'stampede.compact-lists';
const ignoredKey = 'stampede.show-ignored-files';
const railKey = 'stampede.rail-width';
export const finePointer = new MediaQuery('(pointer: fine)');
export const fileVisibility = $state({ includeIgnored: false });
export const listDensity = $state({ compact: false });
export const sidebarPosition = $state<{ side: SidebarSide; width?: number }>({ side: 'left' });
export const projectRail = $state<{ width?: number }>({});

export function loadSidebarPreferences() {
	try {
		fileVisibility.includeIgnored = localStorage.getItem(ignoredKey) === 'true';
		listDensity.compact = localStorage.getItem(compactKey) === 'true';
		sidebarPosition.side = localStorage.getItem(key) === 'right' ? 'right' : 'left';
		sidebarPosition.width = Number(localStorage.getItem(widthKey)) || undefined;
		projectRail.width = Number(localStorage.getItem(railKey)) || undefined;
	} catch {
		sidebarPosition.side = 'left';
	}
}

export function selectIgnoredFiles(show: boolean) {
	fileVisibility.includeIgnored = show;
	try {
		if (show) localStorage.setItem(ignoredKey, 'true');
		else localStorage.removeItem(ignoredKey);
	} catch {}
}

export function selectCompactLists(compact: boolean) {
	listDensity.compact = compact;
	try {
		if (compact) localStorage.setItem(compactKey, 'true');
		else localStorage.removeItem(compactKey);
	} catch {}
}

export function selectSidebarSide(side: SidebarSide) {
	sidebarPosition.side = side;
	try {
		localStorage.setItem(key, side);
	} catch {}
}

export function selectSidebarWidth(width: number) {
	sidebarPosition.width = width;
	try {
		localStorage.setItem(widthKey, String(width));
	} catch {}
}

export function selectRailWidth(width: number) {
	projectRail.width = width;
	try {
		localStorage.setItem(railKey, String(width));
	} catch {}
}
