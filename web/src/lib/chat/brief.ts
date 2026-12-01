import { separator, shortenHome, splitPath, type HostInfo } from '#lib/paths.ts';

export function brief(text: string, host: HostInfo) {
	function pathLabel(word: string) {
		const path = shortenHome(word, host);
		const parts = splitPath(path, host);
		if (parts.length < 6) return path;
		return [...parts.slice(0, 2), '…', ...parts.slice(-2)].join(separator(host));
	}
	return text.replace(/"[^"]*"|'[^']*'|[^\s'"]+/g, (word) => {
		if (/^['"]/.test(word)) return word[0] + pathLabel(word.slice(1, -1)) + word.at(-1);
		const equal = word.indexOf('=');
		return equal >= 0 ? word.slice(0, equal + 1) + pathLabel(word.slice(equal + 1)) : pathLabel(word);
	});
}
