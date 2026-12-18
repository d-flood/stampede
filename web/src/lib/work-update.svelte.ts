import { untrack } from 'svelte';
import type { Agent } from '#lib/config.svelte.ts';
import { loadToolkit, setupBusy } from '#lib/toolkit.svelte.ts';

type Offer = { version: string; entries: { version: string; notes: string[] }[] };

async function request(action: string, args: { version?: string; install?: boolean } = {}) {
	const response = await fetch('/api/work-update', {
		method: 'POST',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify({ action, ...args })
	});
	if (!response.ok) throw new Error(await response.text());
	return response.json();
}

export const desktop = $state({
	tray: null as 'direct' | 'store' | null,
	offer: null as Offer | null,
	checking: false,
	progress: '',
	error: ''
});

export async function checkDesktop() {
	if (desktop.tray !== 'direct' || desktop.checking || desktop.progress) return;
	desktop.checking = true;
	desktop.error = '';
	try {
		desktop.offer = await request('check');
	} catch (error) {
		desktop.error = error instanceof Error ? error.message : String(error);
	} finally {
		desktop.checking = false;
	}
}

export function scheduleDesktopChecks() {
	untrack(() => void checkDesktop());
	const timer = setInterval(checkDesktop, 30 * 60 * 1000);
	return () => clearInterval(timer);
}

export async function updateDesktop(agents: Agent[], blocked: () => string, save: () => Promise<void>) {
	const version = desktop.offer?.version;
	if (desktop.tray !== 'direct' || !version || desktop.progress || desktop.checking || setupBusy() || blocked()) return;
	desktop.error = '';
	try {
		if (agents.length) {
			desktop.progress = 'Updating Agents…';
			const result = await loadToolkit({ action: 'update', agents });
			if (!result || result.some((entry) => agents.includes(entry.agent) && entry.work?.error)) {
				throw new Error('An Agent update failed. Stampede Work didn’t restart.');
			}
		}
		desktop.progress = 'Downloading and verifying…';
		await request('download', { version });
		await save();
		const reason = blocked() || (setupBusy() ? 'Agent setup is in progress.' : '');
		if (reason) {
			await request('finish', { install: false });
			throw new Error('Update paused. ' + reason);
		}
		desktop.progress = 'Installing and restarting…';
		await request('finish', { install: true });
	} catch (error) {
		desktop.progress = '';
		desktop.error = error instanceof Error ? error.message : String(error);
	}
}
