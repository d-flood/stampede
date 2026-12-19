import { hostOf } from '#lib/host.ts';
import type { HostInfo, Tool } from '#lib/paths.ts';

const allTools: Tool[] = ['terminals', 'language-servers', 'dev-browser'];
let facts = $state.raw<Record<string, HostInfo>>({});
const unknown: HostInfo = { os: 'linux', home: '', edition: 'stampede', tools: allTools, local: false };

export function rememberHost(host: string | undefined, info: Partial<HostInfo> & Pick<HostInfo, 'os' | 'home'>) {
	const key = host ?? '';
	const next: HostInfo = {
		os: info.os,
		msix: info.msix,
		home: info.home,
		edition: info.edition ?? 'stampede',
		tools: info.tools ?? allTools,
		local: info.local ?? false
	};
	const previous = facts[key];
	if (
		previous &&
		previous.os === next.os &&
		previous.msix === next.msix &&
		previous.home === next.home &&
		previous.edition === next.edition &&
		previous.local === next.local &&
		previous.tools.length === next.tools.length &&
		previous.tools.every((tool, index) => tool === next.tools[index])
	) return;
	facts = { ...facts, [key]: next };
}

export function hostInfo(host?: string): HostInfo {
	return facts[host ?? ''] ?? unknown;
}

export function projectHost(projectId: string): HostInfo {
	return hostInfo(hostOf(projectId));
}
