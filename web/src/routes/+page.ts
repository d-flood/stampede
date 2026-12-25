import { loadConfig } from '#lib/config.svelte.ts';
import { prefetchChat } from '#lib/device.svelte.ts';
import { loadLayout, savedActiveTabs } from '#lib/layout.ts';
import { loadArtifactView, loadBrowser, loadChatView, loadEpicView, loadTerminalView } from '#lib/shell/lazy.ts';

function preloadActive() {
	for (const tab of savedActiveTabs()) {
		switch (tab.kind) {
			case 'chat':
				void loadChatView();
				prefetchChat(tab.id);
				break;
			case 'terminal':
				void Promise.resolve(loadTerminalView()).then((module) => module.ensureGhostty());
				break;
			case 'browser':
				void loadBrowser();
				break;
			case 'artifact':
				void loadArtifactView();
				break;
			case 'epic':
				void loadEpicView();
				break;
			case 'file':
			case 'config':
			case 'diff':
				void import('#lib/shell/Editor.svelte');
				break;
		}
	}
}

export async function load() {
	const layout = loadLayout().then(() => preloadActive());
	await Promise.all([loadConfig(), layout]);
}
