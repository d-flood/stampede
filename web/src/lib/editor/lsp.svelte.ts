import { projectHost } from '#lib/host-info.svelte.ts';
import { supports } from '#lib/host-features.ts';
import { fileUri, fromFileUri, join, relative } from '#lib/paths.ts';
import type { ClientMessage, Device, ServerMessage } from '#lib/device.svelte.ts';
import type { Session } from '#lib/editor/lsp-editor.ts';
import { hostOf } from '#lib/host.ts';
import type { Compartment } from '@codemirror/state';
import type { EditorView } from '@codemirror/view';

export type State = 'off' | 'starting' | 'on' | 'error';

export type Attached = { view: EditorView; compartment: Compartment; path: string; languageId: string; editor: boolean; shown: boolean };

export class LanguageServers {
	switches = $state<Record<string, boolean>>({});
	states = $state<Record<string, State>>({});
	sessions = new Map<string, Session>();
	#device: (projectId: string) => Device;
	#root: (projectId: string) => string | undefined;
	#open: (projectId: string, path: string) => void;
	#waiting = new Map<string, (view: EditorView | null) => void>();

	constructor(device: (projectId: string) => Device, root: (projectId: string) => string | undefined, open: (projectId: string, path: string) => void) {
		this.#device = device;
		this.#root = root;
		this.#open = open;
	}

	send(projectId: string, message: ClientMessage) {
		this.#device(projectId).send(message);
	}

	root(projectId: string) {
		return this.#root(projectId);
	}

	toggle(projectId: string) {
		if (!supports(projectHost(projectId), 'language-servers')) return;
		this.send(projectId, { type: 'lsp.switch', projectId, on: !this.switches[projectId] });
	}

	message(message: ServerMessage, host?: string) {
		switch (message.type) {
			case 'hello':
				for (const session of this.sessions.values()) if (hostOf(session.projectId) === host) session.update('off');
				break;
			case 'lsp.switch':
				this.switches[message.projectId] = message.on;
				for (const session of this.sessions.values()) {
					if (message.on && session.projectId === message.projectId && session.shown) {
						this.send(session.projectId, { type: 'lsp.open', channel: session.channel });
					}
				}
				break;
			case 'lsp.state':
				this.sessions.get(message.channel)?.update(message.state);
				break;
			case 'lsp':
				this.sessions.get(message.channel)?.receive(message.message);
				break;
			case 'fs.changed': {
				const root = this.#root(message.projectId);
				if (!root) break;
				const info = projectHost(message.projectId);
				const changes = message.paths.map((path) => ({ uri: fileUri(join(info, root, path), info), type: 2 }));
				for (const session of this.sessions.values()) {
					if (session.projectId === message.projectId) session.changed(changes);
				}
				break;
			}
		}
	}

	displayed(view: EditorView, shown: boolean) {
		for (const session of this.sessions.values()) session.show(view, shown);
	}

	attached(entry: Attached) {
		const resolve = this.#waiting.get(entry.path);
		if (entry.editor && resolve) {
			this.#waiting.delete(entry.path);
			resolve(entry.view);
		}
	}

	display(session: Session, target: string): Promise<EditorView | null> {
		const root = this.#root(session.projectId);
		const host = projectHost(session.projectId);
		const below = root && relative(root, fromFileUri(decodeURIComponent(target), host), host);
		if (!root || !below) return Promise.resolve(null);
		const path = join(host, root, below);
		this.#open(session.projectId, below);
		const open = [...session.views].find((entry) => entry.editor && entry.path === path);
		if (open) return Promise.resolve(open.view);
		this.#waiting.get(path)?.(null);
		return new Promise((resolve) => {
			this.#waiting.set(path, resolve);
			setTimeout(() => {
				if (this.#waiting.get(path) !== resolve) return;
				this.#waiting.delete(path);
				resolve(null);
			}, 10_000);
		});
	}
}
