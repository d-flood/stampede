import '#lib/config.svelte.ts';
import { preconnect, prefetchChat } from '#lib/device.svelte.ts';
import { hostOf } from '#lib/host.ts';

export const ssr = false;

type SavedTab = { kind: string; id?: string };
type SavedLayout = {
	focusedProject?: string | null;
	projects?: Record<string, { active?: SavedTab | null; split?: { left?: { active?: SavedTab | null }; right?: { active?: SavedTab | null } } | null }>;
};

// Prefetch the active local Chat's transcript as soon as deviceId is confirmed, so chat.attach fires right after hello.
preconnect((raw) => {
	const saved = raw as SavedLayout | null;
	const projectId = saved?.focusedProject ?? null;
	if (projectId && hostOf(projectId)) return;
	const project = projectId ? saved?.projects?.[projectId] : undefined;
	if (!project) return;
	const tabs: SavedTab[] = [];
	if (project.split) {
		if (project.split.left?.active) tabs.push(project.split.left.active);
		if (project.split.right?.active) tabs.push(project.split.right.active);
	} else if (project.active) {
		tabs.push(project.active);
	}
	for (const tab of tabs) {
		if (tab.kind === 'chat' && tab.id) prefetchChat(tab.id);
	}
});
// The router asks for the page code only after it starts; fetching it now overlaps the download with startup.
void import('./+page.svelte');
