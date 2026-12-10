import { goto } from '$app/navigation';
import { page } from '$app/state';

/** What slides over a phone's current Tab: the Project rail from the left or the Sidebar from the right. */
export type Panel = 'projects' | 'sidebar';

let dismissed = $state.raw<App.PageState>();
let dismissedPeek = $state.raw<App.PageState>();

export function panel(): Panel | undefined {
	// Closing waits on a history traversal, so the panel hides right away instead of when it lands.
	return page.state === dismissed ? undefined : page.state.panel;
}

function entry(panel?: Panel, replace = false, phonePeek?: string) {
	return goto(page.url.href, { shallow: true, replace, persistState: true, state: { panel, phoneHome: true, phonePeek } });
}

export function phonePeek() {
	return panel() === 'projects' && page.state !== dismissedPeek ? page.state.phonePeek : undefined;
}

export function openPhonePeek(chatId: string) {
	if (panel() === 'projects') return entry('projects', !!page.state.phonePeek, chatId);
}

export function closePhonePeek() {
	if (!phonePeek()) return;
	dismissedPeek = page.state;
	return back();
}

function back(distance = 1) {
	// Iframes add their own entries to joint session history, so history.back could step an Artifact back instead of this page.
	const previous = 'navigation' in window && navigation.entries()[(navigation.currentEntry?.index ?? 0) - distance];
	if (previous) return navigation.traverseTo(previous.key).finished;
	history.go(-distance);
}

export async function initializePhone(home: boolean) {
	if (page.state.phoneHome) {
		if (!home && panel() === 'projects') await closePanel();
		return;
	}
	const sidebar = panel() === 'sidebar';
	await entry('projects', true);
	if (!home || sidebar) await closePanel();
	if (sidebar) await openPanel('sidebar');
}

export async function openPanel(target: Panel) {
	const current = panel();
	if (current === target) return;
	if (target === 'projects') {
		if (page.state.phoneHome) await back(current === 'sidebar' ? 2 : 1);
		else await entry('projects', true);
	} else {
		if (current === 'projects') await closePanel();
		if (!page.state.phoneHome) await initializePhone(false);
		await entry('sidebar');
	}
}

export function closePanel() {
	const current = panel();
	if (!current) return;
	dismissed = page.state;
	if (current === 'projects') return entry(undefined, !!page.state.phonePeek);
	return back();
}
