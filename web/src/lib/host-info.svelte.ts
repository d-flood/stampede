import { hostOf } from '#lib/host.ts';
import type { HostInfo } from '#lib/paths.ts';

let facts = $state.raw<Record<string, HostInfo>>({});
const unknown: HostInfo = { os: 'linux', home: '' };

export function rememberHost(host: string | undefined, info: HostInfo) {
	const key = host ?? '';
	if (facts[key]?.os === info.os && facts[key]?.home === info.home) return;
	facts = { ...facts, [key]: info };
}

export function hostInfo(host?: string): HostInfo {
	return facts[host ?? ''] ?? unknown;
}

export function projectHost(projectId: string): HostInfo {
	return hostInfo(hostOf(projectId));
}
