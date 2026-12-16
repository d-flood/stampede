const clearers: (() => void)[] = [];

export function registerMarkdownClearer(clear: () => void) {
	clearers.push(clear);
}

export function clearMarkdownCache() {
	for (const clear of clearers) clear();
}
