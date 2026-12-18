import { on } from 'svelte/events';

type Source = { identity: string };
let pointer = $state.raw<Source>();
let keyboard = $state.raw<Source>();

export function linkTab(identity: string, selected?: () => boolean) {
	return (node: HTMLElement) => {
		const source = { identity };
		const leave = () => { if (pointer === source) pointer = undefined; };
		const blur = () => { if (keyboard === source) keyboard = undefined; };
		const off = [
			on(node, 'pointerenter', (event) => { if (event.pointerType !== 'touch') pointer = source; }),
			on(node, 'pointerleave', leave),
			on(node, 'pointercancel', leave),
			on(node, 'focusin', (event) => {
				if ((event.target as Element).matches(':focus-visible')) keyboard = source;
			}),
			on(node, 'focusout', blur)
		];
		$effect(() => {
			if (!selected?.() || !matchMedia('(hover: hover)').matches) return;
			keyboard = source;
			return blur;
		});
		$effect(() => {
			node.toggleAttribute('data-linked', (pointer ?? keyboard)?.identity === identity);
		});
		return () => {
			leave();
			blur();
			for (const stop of off) stop();
		};
	};
}
