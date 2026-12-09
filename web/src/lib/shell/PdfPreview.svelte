<script lang="ts">
	import type { PDFDocumentProxy, RenderTask } from 'pdfjs-dist';

	let { data, onready, onerror }: { data: ArrayBuffer; onready(): void; onerror(message: string): void } = $props();
	let pdf = $state.raw<PDFDocumentProxy>();
	let aspect = $state('');
	let width = $state(0);

	$effect(() => {
		const bytes = data;
		let disposed = false;
		let destroy: (() => void) | undefined;
		(async () => {
			const [pdfjs, worker] = await Promise.all([import('pdfjs-dist'), import('pdfjs-dist/build/pdf.worker.min.mjs?url')]);
			if (disposed) return;
			pdfjs.GlobalWorkerOptions.workerSrc = worker.default;
			// pdf.js transfers the buffer it is given to its worker.
			const task = pdfjs.getDocument({ data: new Uint8Array(bytes.slice(0)) });
			destroy = () => task.destroy();
			const loaded = await task.promise;
			const first = (await loaded.getPage(1)).getViewport({ scale: 1 });
			if (disposed) return;
			aspect = `${first.width} / ${first.height}`;
			pdf = loaded;
			onready();
		})().catch((error) => {
			if (!disposed) onerror(error?.name === 'PasswordException' ? 'This PDF is password-protected.' : 'Unable to read this PDF.');
		});
		return () => {
			disposed = true;
			pdf = undefined;
			destroy?.();
		};
	});

	function page(doc: PDFDocumentProxy, number: number) {
		return (frame: HTMLDivElement) => {
			const shown = width;
			if (!shown) return;
			const canvas = frame.firstElementChild as HTMLCanvasElement;
			let task: RenderTask | undefined;
			let rendered = false;
			const release = () => {
				task?.cancel();
				task = undefined;
				rendered = false;
				canvas.width = canvas.height = 0;
			};
			const observer = new IntersectionObserver(async ([entry]) => {
				if (!entry.isIntersecting) return release();
				if (rendered) return;
				rendered = true;
				try {
					const page = await doc.getPage(number);
					if (!rendered) return;
					const base = page.getViewport({ scale: 1 });
					frame.style.aspectRatio = `${base.width} / ${base.height}`;
					const viewport = page.getViewport({ scale: (frame.clientWidth * devicePixelRatio) / base.width });
					canvas.width = Math.floor(viewport.width);
					canvas.height = Math.floor(viewport.height);
					task = page.render({ canvas, viewport });
					await task.promise;
				} catch {}
			}, { root: frame.parentElement, rootMargin: '100% 0px' });
			observer.observe(frame);
			return () => {
				observer.disconnect();
				task?.cancel();
			};
		};
	}
</script>

<div class="preview" bind:clientWidth={width}>
	{#if pdf}
		{#each { length: pdf.numPages }, index}
			<div class="page" role="img" aria-label={`Page ${index + 1} of ${pdf.numPages}`} style:aspect-ratio={aspect} {@attach page(pdf, index + 1)}>
				<canvas></canvas>
			</div>
		{/each}
	{/if}
</div>

<style>
	.preview {
		display: flex;
		box-sizing: border-box;
		flex-direction: column;
		align-items: center;
		gap: var(--space-4);
		height: 100%;
		overflow: auto;
		padding: var(--space-4);
		background: var(--surface-1);
	}

	.page {
		flex: none;
		box-sizing: border-box;
		width: 100%;
		max-width: var(--measure);
		border: var(--border-width) solid var(--border);
		background: var(--surface-2);
		box-shadow: var(--shadow-card);
	}

	canvas {
		display: block;
		width: 100%;
		height: 100%;
	}
</style>
