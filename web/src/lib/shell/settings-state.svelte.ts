import { afterPaint } from '#lib/paint.svelte.ts';
import { notifications, type Notifications } from '#lib/push.ts';

export type Page = 'general' | 'projects' | 'compute' | 'appearance' | 'agents' | 'rigs' | 'clips' | 'browser' | 'cloud-hosts';

const seenKey = 'stampede.update-seen';

function storedSeen() {
	try {
		return localStorage.getItem(seenKey);
	} catch {
		return null;
	}
}

export const settingsState = $state<{ open: boolean; chosen: Page | undefined; seen: string | null; push: Notifications }>({
	open: false,
	chosen: undefined,
	seen: storedSeen(),
	push: 'unsupported'
});

let syncedPush = false;
export function syncPush() {
	if (syncedPush) return;
	syncedPush = true;
	void notifications().then((state) => (settingsState.push = state));
}

afterPaint(syncPush);

export function openSettings(page: Page) {
	settingsState.chosen = page;
	settingsState.open = true;
}

export function markUpdateSeen(value: string) {
	settingsState.seen = value;
	try {
		localStorage.setItem(seenKey, value);
	} catch {}
}
