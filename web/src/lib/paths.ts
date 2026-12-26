export type Edition = 'stampede' | 'work';
export type Tool = 'terminals' | 'language-servers' | 'dev-browser';
export type HostInfo = { os: 'linux' | 'macos' | 'windows'; home: string; edition: Edition; tools: Tool[]; launchers: Tool[]; local: boolean; msix?: boolean };
export type HostPath = Pick<HostInfo, 'os' | 'home'>;

export function separator(host: HostPath): string {
	return host.os === 'windows' ? '\\' : '/';
}

export function splitPath(path: string, host: HostPath): string[] {
	return path.split(host.os === 'windows' ? /[\\/]/ : '/');
}

export function isAbsolute(path: string, host: HostPath): boolean {
	return host.os === 'windows' ? /^(?:[a-z]:[\\/]|[\\/]{2}[^\\/]+[\\/][^\\/]+)/i.test(path) : /^\//.test(path);
}

function native(path: string, host: HostPath): string {
	return host.os === 'windows' ? path.replaceAll('/', '\\') : path;
}

function trimmed(path: string, host: HostPath): string {
	const value = native(path, host);
	return host.os === 'windows' ? value.replace(/\\+$/, '') : value.replace(/\/+$/, '');
}

export function basename(path: string, host: HostPath): string {
	if (host.os === 'windows' && /^[a-z]:[\\/]+$/i.test(path)) return native(path, host);
	return splitPath(trimmed(path, host), host).at(-1) || (isAbsolute(path, host) ? separator(host) : '');
}

export function dirname(path: string, host: HostPath): string {
	const value = trimmed(path, host);
	const sep = separator(host);
	const cut = value.lastIndexOf(sep);
	if (host.os === 'windows') {
		if (/^[a-z]:$/i.test(value)) return value + sep;
		if (/^\\\\[^\\]+\\[^\\]+$/.test(value)) return value;
		if (cut === 2 && /^[a-z]:/i.test(value)) return value.slice(0, 3);
	}
	return cut < 0 ? (isAbsolute(path, host) ? sep : '') : value.slice(0, cut) || sep;
}

export function join(host: HostPath, ...parts: string[]): string {
	const sep = separator(host);
	return parts.filter(Boolean).reduce((path, part) => path
		? trimmed(path, host) + sep + native(part, host).replace(host.os === 'windows' ? /^\\+/ : /^\/+/, '')
		: native(part, host), '');
}

export function relative(root: string, path: string, host: HostPath): string | undefined {
	const prefix = trimmed(root, host) + separator(host);
	const value = native(path, host);
	const fold = (s: string) => host.os === 'windows' ? s.toLowerCase() : s;
	if (!fold(value).startsWith(fold(prefix))) return;
	const rest = value.slice(prefix.length);
	if (rest && !splitPath(rest, host).includes('..')) return splitPath(rest, host).join('/');
}

export function projectRelative(root: string, path: string, host: HostPath): string | undefined {
	if (!isAbsolute(path, host)) return splitPath(path, host).join('/');
	return relative(root, path, host);
}

export function shortenHome(path: string, host: HostPath): string {
	if (!host.home) return path;
	const home = trimmed(host.home, host);
	const value = trimmed(path, host);
	if (host.os === 'windows' ? home.toLowerCase() === value.toLowerCase() : home === value) return '~';
	const rest = relative(host.home, path, host);
	return rest === undefined ? path : join(host, '~', rest);
}

export function fileUri(path: string, host: HostPath): string {
	const windows = host.os === 'windows';
	const value = splitPath(path, host).join('/');
	const unc = windows && value.startsWith('//');
	const encoded = (unc ? value.slice(2) : value).split('/')
		.map((part) => windows && /^[a-z]:$/i.test(part) ? part : encodeURIComponent(part)).join('/');
	return (windows && !unc ? 'file:///' : 'file://') + encoded;
}

export function fromFileUri(path: string, host: HostPath): string {
	const target = path.replace(/^file:\/\/(?:localhost(?=\/))?/i, '');
	if (host.os !== 'windows') return target;
	if (/^\/([a-z]:)/i.test(target)) return native(target.slice(1), host);
	return native(/^\//.test(target) ? target : '//' + target, host);
}

export function documentName(name: string) {
	return name.replace(/([^/])\.(md|markdown)$/i, '$1');
}

export function documentLabels(entries: { name: string; dir?: boolean }[]) {
	const seen = new Set<string>();
	const collisions = new Set<string>();
	for (const { name, dir } of entries) {
		const title = dir ? name : documentName(name);
		if (seen.has(title)) collisions.add(title);
		seen.add(title);
	}
	return (name: string) => {
		const title = documentName(name);
		return collisions.has(title) ? name : title;
	};
}
