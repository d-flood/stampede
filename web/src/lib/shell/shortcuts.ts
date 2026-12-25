import { on } from 'svelte/events';

export function chord(spec: string) {
	const parts = spec.toLowerCase().split('+');
	const key = parts.pop();
	return {
		key: key === 'space' ? ' ' : key,
		ctrlKey: parts.includes('ctrl'),
		metaKey: parts.includes('meta'),
		shiftKey: parts.includes('shift'),
		altKey: parts.includes('alt')
	};
}

function withCtrlOrCmd<T extends string>(key: string, command: T) {
	return ['ctrl', 'meta'].map((mod) => ({ keys: chord(mod + '+' + key), command }));
}

const shared = [
	...withCtrlOrCmd('t', 'new'),
	...withCtrlOrCmd('w', 'close'),
	...withCtrlOrCmd('k', 'palette')
];

const bindings = [
	...shared,
	{ keys: chord('ctrl+shift+t'), command: 'terminal' },
	{ keys: chord('ctrl+shift+o'), command: 'files' },
	{ keys: chord('ctrl+shift+f'), command: 'search' }
] as const;

type SharedCommand = typeof shared[number]['command'];
export type Command = typeof bindings[number]['command'] | 'drawer' | 'home' | 'leader' | 'next' | 'split' | 'rig' | { rig: number | string } | { tab: number };
export type Pending = 'leader' | 'rig';

export function shortcut(event: KeyboardEvent, leader: ReturnType<typeof chord>): Command | undefined {
	const key = event.key.toLowerCase();
	const matches = (keys: ReturnType<typeof chord>) => key === keys.key && event.ctrlKey === keys.ctrlKey &&
		event.metaKey === keys.metaKey && event.altKey === keys.altKey && event.shiftKey === keys.shiftKey;

	if (event.ctrlKey && !event.metaKey && !event.altKey) {
		if (event.code === 'Backquote') return event.shiftKey ? 'home' : 'drawer';
		if (event.shiftKey && /^Digit[1-9]$/.test(event.code)) return { rig: Number(event.code.slice(-1)) - 1 };
		// Leave Ctrl+K to the shell's kill-line.
		if (key === 'k' && event.target instanceof Element && event.target.closest('[aria-label="Terminal input"]')) {
			return event.shiftKey ? 'palette' : undefined;
		}
	}
	return bindings.find(({ keys }) => matches(keys))?.command ?? (matches(leader) ? 'leader' : undefined);
}

export function followup(step: Pending, key: string): Command | undefined {
	if (step === 'rig') return { rig: key };
	if (/^[1-9]$/.test(key)) return { tab: Number(key) - 1 };
	if (key === 'p') return 'palette';
	if (key === 'n') return 'next';
	if (key === 's') return 'split';
	if (key === 'r') return 'rig';
}

type Frame = { element: HTMLIFrameElement; port?: MessagePort };
const frames = new WeakMap<MessageEventSource, Frame>();

export function shortcutFrame(element: HTMLIFrameElement) {
	const source = element.contentWindow!;
	const frame: Frame = { element };
	frames.set(source, frame);
	return () => {
		frame.port?.close();
		frames.delete(source);
	};
}

export function frameShortcuts(run: (command: SharedCommand, target: HTMLIFrameElement) => void) {
	return on(window, 'message', (event) => {
		if (event.data?.type !== 'stampede-shortcuts' || !event.source || event.ports.length !== 1) return;
		const frame = frames.get(event.source);
		// Only the script that runs before page content may establish the channel.
		if (!frame || frame.port) return;
		const { element } = frame;
		if (event.origin !== (element.hasAttribute('srcdoc') ? 'null' : new URL(element.src).origin)) return;
		const [port] = event.ports;
		frame.port = port;
		port.onmessage = ({ data }) => {
			if (data === null) {
				port.close();
				frame.port = undefined;
			} else if (Number.isInteger(data) && document.activeElement === element && document.hasFocus()) {
				const command = shared[data]?.command;
				if (command) run(command, element);
			}
		};
		port.postMessage(shared.map(({ keys }) => Object.entries(keys)));
	});
}
