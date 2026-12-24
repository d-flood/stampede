import type { CloudRecovery, FormerHost } from '#lib/device.svelte.ts';

/** What this Host recorded about former Cloud Hosts; null when it recorded none. */
export const cloudRecovery = $state<{ current: CloudRecovery | null }>({ current: null });

/** The commands that rescue a former Cloud Host's work, filled in with whatever its record still holds. */
export function rescue(host: FormerHost) {
	const address = host.address ?? '<sprite>--default--<organization>@sprites.dev';
	const path = host.path ?? '<path>';
	const name = host.sprite ?? '<sprite>';
	return {
		connect: `ssh ${address}`,
		status: `ssh ${address} 'cd ${path} && git status --short && git log --oneline --branches --not --remotes'`,
		fetch: `git fetch ${address}:${path}/.git '+refs/heads/*:refs/cloud-hosts/${name}/*'`,
		copy: `ssh ${address} 'tar -C ${path} -czf - .' > ${name}.tar.gz`
	};
}
