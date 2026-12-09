import { canvasUrl, hostOf, remoteId } from '#lib/host.ts';
import type { Item } from '#lib/device.svelte.ts';

export class OpenCanvas {
	html = $state<string>();
	renderedVersion = $state(0);
	versions = $state(0);
	version = $state<number>();
	missing = $state(false);
	#request = 0;

	constructor(public projectId: string, public canvas: string) {}

	get id() {
		return `canvas:${this.canvas}`;
	}

	get name() {
		return canvasName(this.canvas);
	}

	async load(version: number | undefined) {
		const request = ++this.#request;
		this.version = version;
		const response = await fetch(canvasUrl(hostOf(this.projectId), this.canvas, version)).catch(() => undefined);
		const html = response?.ok ? await response.text() : undefined;
		if (request !== this.#request) return;
		this.missing = html === undefined;
		if (html === undefined) return;
		this.versions = Number(response!.headers.get('x-canvas-versions'));
		this.renderedVersion = Number(response!.headers.get('x-canvas-version'));
		this.html = html;
	}

	async keep(): Promise<string> {
		const response = await fetch(`${canvasUrl(hostOf(this.projectId), this.canvas)}/keep`, {
			method: 'POST',
			headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify({ projectId: remoteId(this.projectId) })
		});
		if (!response.ok) throw new Error(await response.text());
		return (await response.json()).path;
	}

	changed(versions: number) {
		this.versions = versions;
		if (this.version === undefined) this.load(undefined);
	}
}

export function canvasName(canvas: string) {
	return canvas.split('/').at(-1)!.replace(/\.html$/, '');
}

export function canvases(items: Item[]): string[] {
	const written = (items: Item[]): string[] => items.flatMap((item) => (item.kind === 'subagent' ? written(item.items) : item.kind === 'canvas' ? [item.canvas] : []));
	return [...new Set(written(items).reverse())];
}
