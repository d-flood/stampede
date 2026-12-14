import { projectUrl } from '#lib/host.ts';

export type Design = { color: number; layers: [number, number][][] };

export async function generateIcon(id: string, automatic: boolean, hint?: string, signal?: AbortSignal): Promise<Design> {
	const result = await fetch(projectUrl(id, 'icon/generate'), {
		method: 'POST', headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify({ automatic, hint }), signal
	});
	if (!result.ok) throw new Error(await result.text());
	return result.json();
}

export function tileColor(color: number) {
	const style = getComputedStyle(document.documentElement);
	return `color-mix(in oklab, ${style.getPropertyValue('--light-ansi-' + color)} 80%, ${style.getPropertyValue('--dark-bg')})`;
}

export function png(canvas: HTMLCanvasElement) {
	return new Promise<Blob>((resolve, reject) => canvas.toBlob((blob) => blob ? resolve(blob) : reject(new Error('Unable to prepare this image.')), 'image/png'));
}

export function drawIcon(design: Design) {
	const canvas = document.createElement('canvas');
	canvas.width = canvas.height = 256;
	const context = canvas.getContext('2d');
	if (!context) throw new Error('Unable to draw this icon.');
	const background = tileColor(design.color);
	const paper = getComputedStyle(document.documentElement).getPropertyValue('--light-bg');
	context.scale(8, 8);
	context.fillStyle = background;
	context.fillRect(0, 0, 32, 32);
	design.layers.forEach((points, index) => {
		context.fillStyle = `color-mix(in oklab, ${paper} ${[38, 68, 98][index % 3]}%, ${background})`;
		context.beginPath();
		for (const [x, y] of points) context.lineTo(x, y);
		context.fill();
	});
	return canvas;
}

export async function saveIcon(id: string, blob?: Blob, source: 'generated' | 'automatic' | 'image' = 'image') {
	const result = await fetch(projectUrl(id, blob ? 'icon?source=' + source : 'icon'), blob ? {
		method: 'PUT', headers: { 'Content-Type': 'image/png' }, body: blob
	} : { method: 'DELETE' });
	if (!result.ok) throw new Error(await result.text());
}

export async function generateOnOpen(id: string) {
	const design = await generateIcon(id, true);
	await saveIcon(id, await png(drawIcon(design)), 'automatic');
}
