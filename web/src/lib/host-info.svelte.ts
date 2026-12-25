import type { HostInfo, Tool } from '#lib/paths.ts';

const allTools: Tool[] = ['terminals', 'language-servers', 'dev-browser'];
let facts = $state.raw<HostInfo | undefined>(undefined);
const unknown: HostInfo = { os: 'linux', home: '', edition: 'stampede', tools: allTools, launchers: allTools, local: false };

export function rememberHost(info: Partial<HostInfo> & Pick<HostInfo, 'os' | 'home'>) {
	const next: HostInfo = {
		os: info.os,
		msix: info.msix,
		home: info.home,
		edition: info.edition ?? 'stampede',
		tools: info.tools ?? allTools,
		launchers: info.launchers ?? info.tools ?? allTools,
		local: info.local ?? false
	};
	const previous = facts;
	if (
		previous &&
		previous.os === next.os &&
		previous.msix === next.msix &&
		previous.home === next.home &&
		previous.edition === next.edition &&
		previous.local === next.local &&
		same(previous.tools, next.tools) &&
		same(previous.launchers, next.launchers)
	) return;
	facts = next;
}

function same(left: Tool[], right: Tool[]) {
	return left.length === right.length && left.every((tool, index) => tool === right[index]);
}

export function hostInfo(): HostInfo {
	return facts ?? unknown;
}
