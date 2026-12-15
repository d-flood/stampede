import { MediaQuery } from 'svelte/reactivity';

export type SidebarSide = 'left' | 'right';

const key = 'stampede.sidebar-side';
const compactKey = 'stampede.compact-lists';
export const finePointer = new MediaQuery('(pointer: fine)');
export const listDensity = $state({ compact: false });
export const sidebarPosition = $state<{ side: SidebarSide }>({ side: 'left' });

export function loadSidebarPreferences() {
	try {
		listDensity.compact = localStorage.getItem(compactKey) === 'true';
		sidebarPosition.side = localStorage.getItem(key) === 'right' ? 'right' : 'left';
	} catch {
		sidebarPosition.side = 'left';
	}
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
