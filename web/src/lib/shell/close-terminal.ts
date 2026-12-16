import type { Terminal } from '#lib/device.svelte.ts';

export function running(terminal: Terminal) {
	return terminal.state === 'live' && !!terminal.running?.length;
}
