import type { Device } from '#lib/device.svelte.ts';
import { status, type Git, type LineTotals } from '#lib/git.ts';
import { readable, type Readable } from 'svelte/store';

const counts = new WeakMap<Git, Readable<LineTotals | undefined>>();

export function uncommitted(projectId: string, git: Git | undefined, device: Device, repo?: string) {
	if (!git) return readable<LineTotals | undefined>(undefined);
	const existing = counts.get(git);
	if (existing) return existing;
	const { head, changes } = git;
	const store = readable<LineTotals | undefined>(undefined, (set) => {
		let request: AbortController | undefined;
		async function refresh() {
			request?.abort();
			request = new AbortController();
			const { signal } = request;
			set(undefined);
			const project = await status(projectId, signal, { repo }).catch(() => undefined);
			if (signal.aborted) return;
			const selected = repo ? project?.submodules?.find((sub) => sub.path === repo) : project;
			if (!selected) set({ complete: false, added: 0, deleted: 0 });
			else if (selected.head === head && selected.changes.length === changes.length && selected.changes.every(({ path, kind, from }, i) =>
				path === changes[i].path && kind === changes[i].kind && from === changes[i].from
			)) set(selected.totals);
		}
		refresh();
		const paths = new Set(changes.map(({ path }) => path));
		const stop = device.listen({
			message(message) {
				if (message.type !== 'fs.changed' || message.projectId !== projectId) return;
				if (message.overflow || message.paths.some((path) => paths.has(path))) refresh();
			}
		});
		return () => {
			stop();
			request?.abort();
		};
	});
	counts.set(git, store);
	return store;
}
