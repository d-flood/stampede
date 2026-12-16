import { getContext, setContext } from 'svelte';

const key = Symbol('copy-delegate');

export function setCopyDelegate() {
	setContext(key, true);
}

export function hasCopyDelegate(): boolean {
	return getContext<boolean | undefined>(key) === true;
}

export function copyFromClick(event: MouseEvent) {
	const button = (event.target as Element).closest<HTMLElement>('.copy');
	const code = button?.parentElement?.querySelector('code');
	if (!button || !code) return;
	navigator.clipboard.writeText(code.textContent.trimEnd()).then(() => {
		button.dataset.copied = '';
		setTimeout(() => delete button.dataset.copied, 1500);
	});
}
