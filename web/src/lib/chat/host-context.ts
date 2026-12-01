import { getContext, setContext } from 'svelte';
import { projectHost } from '#lib/host-info.svelte.ts';
import type { HostInfo } from '#lib/paths.ts';

const key = Symbol();

export function setChatHost(project: () => string) {
	setContext(key, () => projectHost(project()));
}

export function chatHost(): () => HostInfo {
	return getContext<() => HostInfo>(key) ?? (() => projectHost(''));
}
