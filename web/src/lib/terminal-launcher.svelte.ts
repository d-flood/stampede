import { hostInfo } from '#lib/host-info.svelte.ts';

const key = 'stampede.terminal-launcher';

function stored() {
	try {
		const value = localStorage.getItem(key);
		return value === null ? undefined : value === 'true';
	} catch {
		return undefined;
	}
}

let chosen = $state(stored());

/** Whether New Tab offers a Terminal beside Rigs rather than under Advanced: this browser's choice, else the Edition's default. */
export function terminalPromoted(): boolean {
	return chosen ?? hostInfo().launchers.includes('terminals');
}

export function promoteTerminal(value: boolean) {
	chosen = value;
	try {
		localStorage.setItem(key, String(value));
	} catch {}
}
