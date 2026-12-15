import { loadConfig } from '#lib/config.svelte.ts';
import { loadLayout } from '#lib/layout.ts';

export async function load() {
	await Promise.all([loadConfig(), loadLayout()]);
}
