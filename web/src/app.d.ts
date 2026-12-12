/// <reference types="unplugin-icons/types/svelte5" />

import type { Terminal } from 'ghostty-web';

declare global {
	namespace App {
		interface PageState {
			panel?: import('#lib/phone.svelte.ts').Panel;
			phoneHome?: true;
			phonePeek?: string;
		}
	}

	interface Window {
		terminal?: Terminal;
		stampedeDesktop?: string;
		stampedeWork?: import('#lib/work-update.svelte.ts').WorkApp;
	}
}

declare module 'svelte/elements' {
	interface HTMLTextareaAttributes {
		autocorrect?: 'on' | 'off' | null;
	}
}

export {};
