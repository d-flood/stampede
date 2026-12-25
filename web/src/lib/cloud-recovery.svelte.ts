import type { CloudRecovery, FormerHost } from '#lib/device.svelte.ts';

/** What this Host recorded about former Cloud Hosts; null when it recorded none. */
export const cloudRecovery = $state<{ current: CloudRecovery | null }>({ current: null });

const PLAIN = /^[\w@%+=:,./-]*$/;
// Leave <placeholder>s bare so users can type over them.
const plain = (word: string) => PLAIN.test(word.replace(/<\w+>/g, ''));
const local = (word: string) => (plain(word) ? word : `'${word.replaceAll("'", `'\\''`)}'`);
const remote = (word: string) => (plain(word) ? word : `"${word.replace(/["$`\\]/g, '\\$&')}"`);

/** The commands that rescue a former Cloud Host's work, filled in with whatever its record still holds. */
export function rescue(host: FormerHost) {
	const name = host.sprite ?? '<sprite>';
	const address = host.address ?? `${name}--default--<organization>@sprites.dev`;
	const path = host.path ?? '<path>';
	return {
		status: `ssh ${local(address)} ${local(`cd ${remote(path)} && git status --short && git log --oneline --branches --not --remotes`)}`,
		fetch: `git fetch ${local(`${address}:${path}/.git`)} ${local(`+refs/heads/*:refs/cloud-hosts/${name}/*`)}`,
		copy: `ssh ${local(address)} ${local(`tar -C ${remote(path)} -czf - .`)} > ${local(`${name}.tar.gz`)}`
	};
}
