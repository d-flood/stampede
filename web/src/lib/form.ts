import { on } from 'svelte/events';
import { MediaQuery } from 'svelte/reactivity';

export type Form = 'phone' | 'desktop';

const phone = new MediaQuery('(pointer: coarse) and ((max-width: 767px) or (max-height: 767px))');

export function form(): Form {
	return phone.current ? 'phone' : 'desktop';
}

export function dock(bar: HTMLElement) {
	const viewport = window.visualViewport;
	const panel = bar.parentElement;
	if (!viewport || !panel) return;
	const measure = () => {
		bar.style.marginBottom = `${Math.max(0, panel.getBoundingClientRect().bottom - viewport.offsetTop - viewport.height)}px`;
	};
	measure();
	const off = [on(viewport, 'resize', measure), on(viewport, 'scroll', measure)];
	return () => off.forEach((listener) => listener());
}
