import { untrack } from 'svelte';
import type { Agent } from '#lib/config.svelte.ts';
import { loadToolkit, setupBusy } from '#lib/toolkit.svelte.ts';

type Offer = { version: string; entries: { version: string; notes: string[] }[] };

export interface WorkApp {
	version: string;
	bundled: boolean;
	check(): Promise<Offer | null>;
	download(version: string): Promise<void>;
	finish(install: boolean): Promise<void>;
}

export const desktop = $state({
	offer: null as Offer | null,
	checking: false,
	progress: '',
	error: ''
});

export async function checkDesktop() {
	const app = window.stampedeWork;
	if (!app || desktop.checking || desktop.progress) return;
	desktop.checking = true;
	desktop.error = '';
	try {
		desktop.offer = await app.check();
	} catch (error) {
		desktop.error = String(error);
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
	const app = window.stampedeWork;
	const version = desktop.offer?.version;
	if (!app || !version || desktop.progress || desktop.checking || setupBusy() || blocked()) return;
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
		await app.download(version);
		await save();
		const reason = blocked() || (setupBusy() ? 'Agent setup is in progress.' : '');
		if (reason) {
			await app.finish(false);
			throw new Error('Update paused. ' + reason);
		}
		desktop.progress = 'Installing and restarting…';
		await app.finish(true);
	} catch (error) {
		desktop.progress = '';
		desktop.error = error instanceof Error ? error.message : String(error);
	}
}
