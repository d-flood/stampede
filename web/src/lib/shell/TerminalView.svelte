<script lang="ts" module>
	import { Ghostty, Terminal } from 'ghostty-web';
	import wasmUrl from 'ghostty-web/ghostty-vt.wasm?url';

	let compiled: Promise<WebAssembly.Module> | undefined;
	export function ensureGhostty() {
		return (compiled ??= fetch(wasmUrl)
			.then((response) => {
				if (!response.ok) throw new Error(`Failed to fetch Ghostty WASM: ${response.status}`);
				return response.arrayBuffer();
			})
			.then((bytes) => WebAssembly.compile(bytes)));
	}

	// Each Terminal gets its own WebAssembly.Instance from the shared compiled Module so closing or evicting it releases its linear memory to the OS.
	async function createGhostty(): Promise<Ghostty> {
		const module = await ensureGhostty();
		let exports: WebAssembly.Exports;
		const instance = await WebAssembly.instantiate(module, {
			env: {
				log: (ptr: number, len: number) => {
					const buffer = (exports.memory as WebAssembly.Memory).buffer;
					console.log('[ghostty-vt]', new TextDecoder().decode(new Uint8Array(buffer, ptr, len)));
				}
			}
		});
		exports = instance.exports;
		return new Ghostty(instance);
	}

	type CapturedListener = { type: string; listener: EventListenerOrEventListenerObject; options?: boolean | AddEventListenerOptions };

	// ghostty-web leaks two document listeners on dispose():
	// 1. SelectionManager registers an anonymous 'mousedown' listener it never removes.
	// 2. Terminal.dispose() sets isOpen = false before cleanupComponents(), skipping removeEventListener('mouseup', handleMouseUp).
	// Capture all document listeners added during terminal.open() outside open()'s closure so disposeView() frees WASM memory cleanly.
	function openTrackingDocumentListeners(terminal: Terminal, element: HTMLElement): CapturedListener[] {
		const captured: CapturedListener[] = [];
		const protoAdd = EventTarget.prototype.addEventListener;
		const ownDesc = Object.getOwnPropertyDescriptor(document, 'addEventListener');
		document.addEventListener = function (this: Document, type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions) {
			if (listener) captured.push({ type, listener, options });
			return protoAdd.call(this, type, listener, options);
		} as typeof document.addEventListener;
		try {
			terminal.open(element);
		} finally {
			if (ownDesc) Object.defineProperty(document, 'addEventListener', ownDesc);
			else delete (document as Partial<Document>).addEventListener;
		}
		return captured;
	}
</script>

<script lang="ts">
	import { appearance, type Appearance } from '#lib/config.svelte.ts';
	import type { Device, Project, ServerMessage } from '#lib/device.svelte.ts';
	import type { Cursor } from '#lib/files.svelte.ts';
	import { form } from '#lib/form.ts';
	import { linkify } from '#lib/links.ts';
	import { painted } from '#lib/paint.svelte.ts';
	import Composer from '#lib/shell/Composer.svelte';
	import CopyMode from '#lib/shell/CopyMode.svelte';
	import KeyBar, { control } from '#lib/shell/KeyBar.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Toolbar from '#lib/ui/Toolbar.svelte';
	import { FitAddon } from 'ghostty-web';
	import { onMount, tick, type Snippet } from 'svelte';
	import ArrowElbowDownLeft from '~icons/ph/arrow-elbow-down-left';
	import Clipboard from '~icons/ph/clipboard';
	import Copy from '~icons/ph/copy';
	import NotePencil from '~icons/ph/note-pencil';

	type Props = {
		device: Device;
		terminalId: string;
		pending?: string;
		active: boolean;
		displayed?: boolean;
		focused: boolean;
		ended?: boolean;
		project?: Project;
		onopen?(path: string, cursor?: Cursor): void;
		onbrowse?(url: string): void;
		/** False when the host shows these actions itself, through `controls`. */
		toolbar?: boolean;
		children?: Snippet;
	};

	let { device, terminalId, pending, active, displayed = true, focused, ended = false, project, onopen, onbrowse, toolbar = true, children }: Props = $props();

	let container: HTMLDivElement;
	let view = $state.raw<Terminal>();
	let fit: FitAddon | undefined;
	let leakedListeners: CapturedListener[] = [];
	let channel: number | undefined;
	let size: { cols: number; rows: number } | undefined;
	let early: Uint8Array[] = [];
	let writing = false;
	let filled = $state(false);
	let shown = '';
	let typing = $state(false);
	let ctrl = $state(false);
	let copying = $state<string>();
	let composing = $state(false);
	let pasteFallback = $state(false);
	let composer = $state<Composer>();
	let dragged = $state<number>();
	let wheeled = 0;
	let hidden = $state(document.hidden);
	const live = $derived(device.connection === 'connected');
	let settling = 0;
	let fallback: ReturnType<typeof setTimeout> | undefined;
	let resizing = $state(false);
	const observer = new ResizeObserver(() => {
		const dimensions = fit?.proposeDimensions();
		if (dimensions && view && dimensions.cols === view.cols && dimensions.rows === view.rows && size && dimensions.cols === size.cols && dimensions.rows === size.rows) return;
		resizing = true;
		if (dimensions && view && (dimensions.cols !== view.cols || dimensions.rows !== view.rows)) view.resize(dimensions.cols, dimensions.rows);
		cancelAnimationFrame(settling);
		clearTimeout(fallback);
		// Proposes once the size holds for two frames, so a sliding panel resizes the PTY once.
		settling = requestAnimationFrame(() => (settling = requestAnimationFrame(() => {
			propose();
			fallback = setTimeout(() => (resizing = false), 500);
		})));
	});

	function disposeView() {
		const current = view;
		if (current && window.terminal === current) window.terminal = undefined;
		const canvas = container?.querySelector('canvas');
		if (canvas) {
			canvas.width = 0;
			canvas.height = 0;
		}
		if (current) {
			// ghostty-web's SelectionManager leaves listeners on canvas that pin wasmTerm/ghostty -> WebAssembly.Memory;
			// sever those fields around dispose() so each evicted Terminal's WASM linear memory is immediately collectible.
			const raw = current as unknown as Record<string, Record<string, unknown> | undefined>;
			const sm = raw.selectionManager;
			const wt = raw.wasmTerm;
			const gh = raw.ghostty;
			current.dispose();
			if (sm) {
				sm.wasmTerm = undefined;
				sm.terminal = undefined;
				sm.renderer = undefined;
				sm.textarea = undefined;
			}
			if (wt) {
				wt.memory = undefined;
				wt.exports = undefined;
			}
			if (gh) {
				gh.memory = undefined;
				gh.exports = undefined;
			}
			raw.customWheelEventHandler = undefined;
		}
		for (const { type, listener, options } of leakedListeners) {
			document.removeEventListener(type, listener, options);
		}
		leakedListeners = [];
		fit = undefined;
		view = undefined;
	}

	onMount(() => {
		device.send({ type: 'terminal.attach', terminalId });
		const unlisten = device.listen({ message, output });
		container.addEventListener('focusin', lead);
		container.addEventListener('pointerdown', lead);
		container.addEventListener('keydown', keydown, true);
		container.addEventListener('paste', paste, true);
		document.fonts.addEventListener('loadingdone', redraw);
		return () => {
			container.removeEventListener('focusin', lead);
			container.removeEventListener('pointerdown', lead);
			container.removeEventListener('keydown', keydown, true);
			container.removeEventListener('paste', paste, true);
			document.fonts.removeEventListener('loadingdone', redraw);
			observer.disconnect();
			cancelAnimationFrame(settling);
			clearTimeout(fallback);
			unlisten();
			if (channel !== undefined) device.send({ type: 'terminal.detach', channel });
			disposeView();
			container.replaceChildren();
		};
	});

	$effect(() => {
		const next = appearance();
		const key = JSON.stringify(next);
		if (key === shown) return;
		let stale = false;
		Promise.all([createGhostty(), document.fonts.load(`15px ${next.fontFamily}`)]).then(([ghostty]) => {
			if (stale) return;
			shown = key;
			open(next, ghostty);
		});
		return () => {
			stale = true;
		};
	});

	$effect(() => {
		if (active && filled) painted(terminalId);
	});

	$effect(() => {
		if (!view) return;
		const canvas = container?.querySelector('canvas');
		if (active && displayed && !hidden) {
			view.resume();
			if (canvas && (canvas.width === 0 || canvas.height === 0)) view.renderNow(true);
		} else {
			view.pause();
			// Release GPU canvas backing texture while hidden; resume() recreates and repaints it on demand.
			if (canvas) {
				canvas.width = 0;
				canvas.height = 0;
			}
		}
	});

	$effect(() => {
		if (!focused || !view) return;
		window.terminal = view;
		if (form() !== 'desktop') return;
		if (composing || pending) composer?.focus();
		// ghostty-web's focus() retries on a timer, which can steal focus from a Drawer opened in between.
		else view.element?.focus();
	});

	// ghostty-web draws glyphs with whatever fonts are loaded and doesn't redraw when fallbacks such as Nerd symbols arrive.
	function redraw() {
		view?.renderNow(true);
	}

	// ghostty-web can't change its theme after open(), so a new look gets a
	// new view, re-attached for a fresh snapshot.
	function open({ theme, fontFamily, fontSize, scrollback }: Appearance, ghostty: Ghostty) {
		const replaced = !!view;
		disposeView();
		const element = document.createElement('div');
		container.replaceChildren(element);
		// ghostty-web measures scrollback in bytes; reserve 512 B per configured row to bound per-terminal WASM memory.
		const next = new Terminal({ ...size, ghostty, theme, fontFamily, fontSize, disableStdin: ended, scrollback: scrollback * 512 });
		fit = new FitAddon();
		next.loadAddon(fit);
		// ghostty-web's open() takes focus; only the focused effect may.
		const { focus } = next;
		next.focus = () => {};
		leakedListeners = openTrackingDocumentListeners(next, element);
		next.focus = focus;
		observer.disconnect();
		observer.observe(element);
		for (const input of [element, next.textarea]) {
			for (const name of ['autocomplete', 'autocorrect', 'autocapitalize']) input?.setAttribute(name, 'off');
			input?.setAttribute('spellcheck', 'false');
		}
		// ghostty-web reads beforeinput only on its textarea, so text a soft keyboard commits to the focused element would be lost.
		element.addEventListener('beforeinput', (event) => {
			if (event.target === element && event.inputType === 'insertText' && event.data && !event.isComposing) send(event.data);
		});
		if (onopen) linkify(next, () => project, onopen, onbrowse);
		next.attachCustomWheelEventHandler((event) => {
			if (!next.hasMouseTracking()) return false;
			scroll(lines(event), event);
			return true;
		});
		next.onData((data) => {
			if (!writing) send(data);
		});
		view = next;
		filled = false;
		if (!replaced) {
			early.splice(0).forEach(fill);
			return;
		}
		if (channel !== undefined) device.send({ type: 'terminal.detach', channel });
		channel = undefined;
		device.send({ type: 'terminal.attach', terminalId });
	}

	function message(message: ServerMessage) {
		switch (message.type) {
			case 'hello':
				channel = undefined;
				early = [];
				device.send({ type: 'terminal.attach', terminalId });
				break;
			case 'terminal.attached':
				if (message.terminalId !== terminalId) break;
				if (channel !== undefined) device.send({ type: 'terminal.detach', channel });
				channel = message.channel;
				size = { cols: message.cols, rows: message.rows };
				early = [];
				if (!view) break;
				view.resize(message.cols, message.rows);
				write('\x1bc');
				propose();
				break;
			case 'terminal.resized':
				if (message.terminalId !== terminalId) break;
				size = { cols: message.cols, rows: message.rows };
				view?.resize(message.cols, message.rows);
				resizing = false;
				break;
		}
	}

	function output(from: number, bytes: Uint8Array) {
		if (from !== channel) return;
		if (view) fill(bytes);
		else early.push(bytes);
	}

	function fill(bytes: Uint8Array) {
		write(bytes);
		filled = true;
	}

	// Query responses come from the holder; ghostty-web's own ones are
	// emitted synchronously inside write() and dropped by onData.
	function write(data: string | Uint8Array) {
		writing = true;
		view?.write(data);
		writing = false;
	}

	function send(data: string) {
		if (ctrl) {
			ctrl = false;
			data = control(data);
		}
		input(data);
	}

	function input(data: string) {
		if (channel !== undefined && live) device.input(channel, data);
	}

	// ghostty-web reports clicks but never the wheel, which it turns into arrow keys on the
	// alternate screen, so apps tracking the mouse, like Claude Code, get wheel reports from here.
	function scroll(amount: number, at?: { clientX: number; clientY: number }) {
		if (!view) return;
		const tracking = view.hasMouseTracking();
		if (!tracking && view.buffer.active.type === 'normal') return view.scrollLines(amount);
		wheeled += amount;
		const count = Math.trunc(wheeled);
		wheeled -= count;
		if (!count) return;
		if (!tracking) return input((count < 0 ? '\x1b[A' : '\x1b[B').repeat(Math.abs(count)));
		const button = count < 0 ? 64 : 65;
		const [col, row] = cell(at);
		const report = view.getMode(1006)
			? `\x1b[<${button};${col};${row}M`
			: `\x1b[M${String.fromCharCode(32 + button, 32 + col, 32 + row)}`;
		input(report.repeat(Math.abs(count)));
	}

	function grid() {
		return container.querySelector('canvas')?.getBoundingClientRect();
	}

	function cell(at?: { clientX: number; clientY: number }) {
		const rect = grid();
		if (!view) return [1, 1];
		if (!at || !rect) return [Math.ceil(view.cols / 2), Math.ceil(view.rows / 2)];
		const clamp = (value: number, max: number) => Math.min(max, Math.max(1, Math.floor(value) + 1));
		return [
			clamp(((at.clientX - rect.left) / rect.width) * view.cols, view.cols),
			clamp(((at.clientY - rect.top) / rect.height) * view.rows, view.rows)
		];
	}

	function rowHeight() {
		return (grid()?.height ?? 0) / (view?.rows ?? 1) || 1;
	}

	function lines({ deltaY, deltaMode }: WheelEvent) {
		if (deltaMode === WheelEvent.DOM_DELTA_LINE) return deltaY;
		if (deltaMode === WheelEvent.DOM_DELTA_PAGE) return deltaY * (view?.rows ?? 1);
		return deltaY / rowHeight();
	}

	function grab(event: PointerEvent) {
		dragged = event.clientY;
		(event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
	}

	function drag({ clientY }: PointerEvent) {
		if (dragged === undefined) return;
		scroll((dragged - clientY) / rowHeight());
		dragged = clientY;
	}

	function blur({ relatedTarget }: FocusEvent) {
		typing = container.contains(relatedTarget as Node | null);
		if (!typing) ctrl = false;
	}

	function copy() {
		const buffer = view?.buffer.active;
		if (!view || !buffer) return;
		const lines = [];
		for (let y = Math.max(0, buffer.length - view.rows - 2000); y < buffer.length; y++) {
			const line = buffer.getLine(y);
			const cells = Array.from({ length: line?.length ?? 0 }, (_, x) => line?.getCell(x));
			// Blank cells read as '', and the second half of a wide character has width 0.
			lines.push(cells.map((cell) => (cell?.getWidth() ? cell.getChars() || ' ' : '')).join('').trimEnd());
		}
		copying = lines.join('\n').trimEnd();
	}

	function compose(text: string, enter: boolean) {
		if (channel === undefined || !view || !live || ended) return false;
		text = text.replace(/\r\n?/g, '\n');
		const pasted = view.hasBracketedPaste() ? `\x1b[200~${text}\x1b[201~` : text.replaceAll('\n', '\r');
		device.input(channel, enter ? `${pasted}\r` : pasted);
		return true;
	}

	function submit(text: string) {
		if (channel === undefined || !view || !live || ended || !text.trim()) return false;
		text = text.replace(/\r\n?/g, '\n');
		const pasted = view.hasBracketedPaste() ? `\x1b[200~${text}\x1b[201~` : text.replaceAll('\n', '\r');
		device.send({ type: 'terminal.submit', terminalId, text: `${pasted}\r` });
		return true;
	}

	function paste(event: ClipboardEvent) {
		event.preventDefault();
		event.stopPropagation();
		const text = event.clipboardData?.getData('text/plain');
		if (text) compose(text, false);
	}

	async function pasteClipboard() {
		try {
			if (compose(await navigator.clipboard.readText(), false)) {
				pasteFallback = false;
				view?.textarea?.focus();
			}
		} catch {
			pasteFallback = true;
			startComposing();
		}
	}

	async function startComposing() {
		composing = true;
		await tick();
		composer?.focus();
	}

	function newline() {
		if (ended) return;
		if (view?.hasBracketedPaste()) compose('\n', false);
		else input('\x1b[13;2u');
		view?.textarea?.focus();
	}

	function keydown(event: KeyboardEvent) {
		if (event.isComposing) return;
		const key = event.key.toLowerCase();
		if (key === 'c' && !event.altKey && ((event.ctrlKey && event.shiftKey && !event.metaKey) || (event.metaKey && !event.ctrlKey && !event.shiftKey))) {
			event.preventDefault();
			event.stopPropagation();
			const text = view?.getSelection();
			if (text) navigator.clipboard.writeText(text).catch(() => (copying = text));
		} else if (key === 'c' && event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
			event.preventDefault();
			event.stopPropagation();
			if (!ended) input('\x03');
		} else if (ended) return;
		else if (key === 'v' && (event.ctrlKey || event.metaKey) && !event.altKey) {
			event.stopPropagation();
			view?.textarea?.focus();
		} else if (event.key === 'Enter' && event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey) {
			event.preventDefault();
			event.stopPropagation();
			newline();
		}
	}

	function propose() {
		const size = fit?.proposeDimensions();
		if (channel !== undefined && size) device.send({ type: 'terminal.resize', terminalId, ...size });
	}

	function lead() {
		device.send({ type: 'terminal.focus', terminalId });
	}

	export function controls() {
		return {
			live,
			ended,
			composing,
			paste: pasteClipboard,
			newline,
			copy,
			compose: () => (composing ? (composing = false) : startComposing())
		};
	}

	export function focus() {
		view?.focus();
	}
</script>

<svelte:document onvisibilitychange={() => (hidden = document.hidden)} />

<div class="panel" role="tabpanel" hidden={!active}>
	{#if toolbar}<Toolbar>
		{#if !ended}
			<IconButton label="Paste" title="Paste" disabled={!live} onclick={pasteClipboard}><Clipboard /></IconButton>
			<IconButton label="Newline" title="Insert newline (Shift+Enter)" disabled={!live} onclick={newline}>
				<ArrowElbowDownLeft />
			</IconButton>
			<IconButton label="Composer" pressed={composing} onclick={() => (composing ? (composing = false) : startComposing())}>
				<NotePencil />
			</IconButton>
		{:else}
			<IconButton label="Copy mode" onclick={copy}><Copy /></IconButton>
		{/if}
	</Toolbar>{/if}
	{@render children?.()}
	<div class="view">
		<div class="terminal" class:resizing title="Copy selection (Ctrl+Shift+C or Cmd+C)" bind:this={container} onfocusin={() => (typing = true)} onfocusout={blur}></div>
		{#if form() === 'phone'}
			<div
				class="rail"
				class:dragging={dragged !== undefined}
				aria-hidden="true"
				onpointerdown={grab}
				onpointermove={drag}
				onpointerup={() => (dragged = undefined)}
				onpointercancel={() => (dragged = undefined)}
			></div>
		{/if}
	</div>
	{#if typing && !ended && form() === 'phone'}
		<KeyBar bind:ctrl disabled={!live} application={() => !!view?.getMode(1)} onkey={send} oncopy={copy} />
	{/if}
	{#if pending && !ended}
		<Composer bind:this={composer} id={`pending:${terminalId}`} draft={pending} code disabled={!live || !filled} onsend={submit}>
			{#snippet actions(text, clear)}
				<span role="status">Review command before running</span>
				<Button variant="primary" disabled={!text.trim() || !live || !filled} onclick={() => { if (submit(text)) clear(); }}>Run</Button>
			{/snippet}
		</Composer>
	{:else if composing && !ended}
		{#if pasteFallback}
			<p role="status">Clipboard access unavailable. Paste into Composer, then choose Insert.</p>
		{/if}
		<Composer bind:this={composer} id={terminalId} disabled={!live} onsend={compose} />
	{/if}
</div>

<CopyMode bind:text={copying} />

<style>
	.panel {
		display: flex;
		flex-direction: column;
		height: 100%;
	}

	.panel[hidden] {
		display: none;
	}


	.view {
		display: flex;
		flex: 1;
		min-height: 0;
	}

	.terminal {
		flex: 1;
		min-width: 0;
		min-height: 0;
		padding: var(--space-2) 0 var(--space-2) var(--space-4);
		overflow: auto;
	}

	.resizing {
		overflow: hidden;
	}

	.rail {
		position: relative;
		z-index: 1;
		display: flex;
		flex: none;
		align-items: center;
		justify-content: center;
		width: calc(var(--target-min) / 2);
		border-left: var(--border-width) solid var(--border);
		background: var(--surface-1);
		touch-action: none;
	}

	.rail::before {
		content: '';
		width: var(--space-1);
		height: var(--target-min);
		border-radius: var(--radius-lg);
		background: var(--muted-fg);
	}

	.rail::after {
		content: '';
		position: absolute;
		inset: 0 0 0 calc(var(--target-min) / -2);
	}

	.rail.dragging {
		background: var(--hover);
	}

	.terminal > :global(div) {
		height: 100%;
	}
</style>
