import type { Attachment } from 'svelte/attachments';

export function frameClose(onclose: () => void): Attachment<HTMLIFrameElement> {
	return (frame) => {
		function receive(event: MessageEvent) {
			if (event.data?.type !== 'stampede-close-tab' || document.activeElement !== frame) return;
			if (event.source === frame.contentWindow && event.origin === new URL(frame.src).origin) onclose();
		}
		window.addEventListener('message', receive);
		return () => window.removeEventListener('message', receive);
	};
}
