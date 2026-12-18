import { tick } from 'svelte';
import type { Attachment } from 'svelte/attachments';

export type SortableOptions = {
	/** Receives the ids in their new order once, on drop; it must apply that order synchronously. */
	onreorder(order: string[]): void;
	/** Selects each item's grip; touch, pen and keyboard reorder only through it. Without one, only a mouse drags. */
	handle?: string;
	/** Read when a drag starts, so pass a getter to change it without re-attaching. */
	disabled?: boolean;
};

/**
 * Lets the user reorder a list's `[data-sort-id]` descendants by dragging or from the keyboard.
 * Items shift with transforms only and never move in the DOM; `data-sort-label` names an item in announcements.
 */
export function sortable(options: SortableOptions): Attachment<HTMLElement> {
	return (container) => {
		const reduce = matchMedia('(prefers-reduced-motion: reduce)');
		const touched = new Map<HTMLElement, Map<string, [string, string]>>();
		let pending: { item: HTMLElement; x: number; y: number; pointer: number } | undefined;
		let session: Session | undefined;
		let committing = false;
		let suppress = false;
		let disposed = false;
		let frame = 0;
		let live: HTMLElement | undefined;

		type Session = {
			items: HTMLElement[];
			rects: DOMRect[];
			from: number;
			to: number;
			held: HTMLElement;
			keyboard: boolean;
			pointer: number;
			startY: number;
			pointerY: number;
			scroller?: HTMLElement;
			scrollTop: number;
		};

		function style(node: HTMLElement, property: string, value: string) {
			let saved = touched.get(node);
			if (!saved) touched.set(node, (saved = new Map()));
			if (!saved.has(property)) saved.set(property, [node.style.getPropertyValue(property), node.style.getPropertyPriority(property)]);
			node.style.setProperty(property, value);
		}

		function restore() {
			for (const [node, saved] of touched) for (const [property, [value, priority]] of saved) node.style.setProperty(property, value, priority);
			touched.clear();
		}

		const items = () => [...container.querySelectorAll<HTMLElement>('[data-sort-id]')];
		const itemOf = (target: EventTarget | null) => (target instanceof Element ? target.closest<HTMLElement>('[data-sort-id]') : null);
		const handleOf = (target: EventTarget | null) => (options.handle && target instanceof Element ? target.closest<HTMLElement>(options.handle) : null);
		const labelOf = (item: HTMLElement) => item.dataset.sortLabel ?? item.getAttribute('aria-label') ?? item.textContent?.trim() ?? '';
		const still = () => reduce.matches;

		function prepare() {
			if (options.handle) for (const handle of container.querySelectorAll<HTMLElement>(options.handle)) handle.style.touchAction = 'none';
		}
		const observer = options.handle ? new MutationObserver(prepare) : undefined;
		prepare();
		observer?.observe(container, { childList: true, subtree: true });

		function scrollerOf(node: HTMLElement | null): HTMLElement | undefined {
			for (; node; node = node.parentElement) {
				if (/auto|scroll/.test(getComputedStyle(node).overflowY) && node.scrollHeight > node.clientHeight) return node;
			}
		}

		function announce(text: string) {
			if (!live) {
				live = document.createElement('div');
				live.setAttribute('aria-live', 'polite');
				Object.assign(live.style, { position: 'absolute', width: '1px', height: '1px', overflow: 'hidden', clipPath: 'inset(50%)', whiteSpace: 'nowrap' });
				container.after(live);
			}
			live.textContent = text;
		}

		function begin(held: HTMLElement, keyboard: boolean, pointer: number, y: number) {
			const list = items();
			const scroller = scrollerOf(container);
			session = { items: list, rects: list.map((item) => item.getBoundingClientRect()), from: list.indexOf(held), to: list.indexOf(held), held, keyboard, pointer, startY: y, pointerY: y, scroller, scrollTop: scroller?.scrollTop ?? 0 };
			getSelection()?.removeAllRanges();
			style(document.body, 'user-select', 'none');
			for (const item of list) if (item !== held) style(item, 'transition', 'transform var(--dur-med) var(--ease-out)');
			const computed = getComputedStyle(held);
			const parent = held.parentElement && getComputedStyle(held.parentElement).display;
			// z-index needs a positioned element unless the item is a flex or grid child.
			if (computed.position === 'static' && !/flex|grid/.test(parent ?? '')) style(held, 'position', 'relative');
			style(held, 'z-index', '1');
			style(held, 'background', 'var(--card)');
			style(held, 'box-shadow', 'var(--shadow-float)');
			if (computed.borderTopLeftRadius === '0px') style(held, 'border-radius', 'var(--radius-md)');
			style(held, 'cursor', 'grabbing');
			style(held, 'transition', `${keyboard || still() ? 'transform var(--dur-med) var(--ease-out), ' : ''}background var(--dur-fast), box-shadow var(--dur-fast)`);
			addEventListener('keydown', escape, true);
		}

		/** The held item's offset once it sits in slot `to`. */
		function slot(state: Session, to: number) {
			const { rects, from } = state;
			return to > from ? rects[to].bottom - rects[from].bottom : to < from ? rects[to].top - rects[from].top : 0;
		}

		function place(state: Session, to: number, dy?: number) {
			const { rects, from } = state;
			state.to = to;
			// Uses the held item's footprint with its following or preceding gap, so uneven heights still close up.
			const down = from + 1 < rects.length ? rects[from + 1].top - rects[from].top : 0;
			const up = from > 0 ? rects[from].bottom - rects[from - 1].bottom : 0;
			state.items.forEach((item, index) => {
				if (index === from) return;
				const offset = index > from && index <= to ? -down : index < from && index >= to ? up : 0;
				style(item, 'transform', offset ? `translateY(${offset}px)` : '');
			});
			style(state.held, 'transform', dy === undefined ? `translateY(${slot(state, to)}px)` : `translateY(${dy}px) scale(1.02)`);
		}

		function follow() {
			const state = session!;
			const { rects, from } = state;
			const held = rects[from];
			const scrolled = (state.scroller?.scrollTop ?? 0) - state.scrollTop;
			const dy = Math.min(rects.at(-1)!.bottom - held.bottom, Math.max(rects[0].top - held.top, state.pointerY + scrolled - state.startY));
			// Takes the slot whose resting offset is nearest, so rows swap halfway whatever their heights.
			let to = from;
			for (let index = 0; index < rects.length; index++) if (Math.abs(dy - slot(state, index)) < Math.abs(dy - slot(state, to))) to = index;
			place(state, to, still() ? undefined : dy);
		}

		function autoscroll() {
			cancelAnimationFrame(frame);
			const state = session;
			if (!state?.scroller || state.keyboard) return;
			const { top, bottom } = state.scroller.getBoundingClientRect();
			const edge = 32;
			const speed = state.pointerY < top + edge ? -(top + edge - state.pointerY) : state.pointerY > bottom - edge ? state.pointerY - (bottom - edge) : 0;
			if (!speed) return;
			frame = requestAnimationFrame(() => {
				if (session !== state) return;
				state.scroller!.scrollTop += Math.max(-edge, Math.min(edge, speed)) / 2;
				follow();
				autoscroll();
			});
		}

		async function settle(node: HTMLElement) {
			const duration = getComputedStyle(container).getPropertyValue('--dur-med').trim();
			const ms = parseFloat(duration) * (duration.endsWith('ms') ? 1 : 1000);
			if (!ms) return;
			await new Promise<void>((resolve) => {
				const done = (event?: TransitionEvent) => {
					if (event && (event.target !== node || event.propertyName !== 'transform')) return;
					node.removeEventListener('transitionend', done);
					clearTimeout(timer);
					resolve();
				};
				const timer = setTimeout(done, ms + 50);
				node.addEventListener('transitionend', done);
			});
		}

		async function drop(commit: boolean) {
			const state = session!;
			session = undefined;
			committing = true;
			cancelAnimationFrame(frame);
			removeEventListener('keydown', escape, true);
			const to = commit ? state.to : state.from;
			if (to === state.from) place(state, state.from);
			style(state.held, 'transition', 'transform var(--dur-med) var(--ease-out), background var(--dur-fast), box-shadow var(--dur-fast)');
			style(state.held, 'transform', `translateY(${slot(state, to)}px)`);
			const focused = state.keyboard && document.activeElement instanceof HTMLElement && state.held.contains(document.activeElement);
			await settle(state.held);
			if (disposed) return;
			const id = state.held.dataset.sortId!;
			if (to !== state.from) {
				const order = state.items.map((item) => item.dataset.sortId!).filter((other) => other !== id);
				order.splice(to, 0, id);
				container.dataset.sorting = '';
				options.onreorder(order);
				await tick();
				if (disposed) return;
			}
			for (const item of state.items) style(item, 'transition', 'none');
			for (const item of state.items) style(item, 'transform', '');
			void container.offsetHeight;
			restore();
			if (focused) [...container.querySelectorAll<HTMLElement>('[data-sort-id]')].find((item) => item.dataset.sortId === id)?.querySelector<HTMLElement>(options.handle!)?.focus();
			requestAnimationFrame(() => delete container.dataset.sorting);
			committing = false;
		}

		function release() {
			removeEventListener('pointermove', pointermove);
			removeEventListener('pointerup', pointerup);
			removeEventListener('pointercancel', pointerup);
			pending = undefined;
		}

		function pointerdown(event: PointerEvent) {
			if (event.button !== 0 || options.disabled || session || committing) return;
			const item = itemOf(event.target);
			if (!item || !container.contains(item)) return;
			const handle = handleOf(event.target);
			if (event.pointerType !== 'mouse' && !(handle && item.contains(handle))) return;
			if ((event.target as Element).closest('[data-sort-ignore], input, textarea, select, [contenteditable]:not([contenteditable="false"])')) return;
			pending = { item, x: event.clientX, y: event.clientY, pointer: event.pointerId };
			addEventListener('pointermove', pointermove);
			addEventListener('pointerup', pointerup);
			addEventListener('pointercancel', pointerup);
		}

		function pointermove(event: PointerEvent) {
			if (pending && !session) {
				if (event.pointerId !== pending.pointer || Math.hypot(event.clientX - pending.x, event.clientY - pending.y) < 4) return;
				begin(pending.item, false, pending.pointer, pending.y);
			}
			if (!session || session.keyboard || event.pointerId !== session.pointer) return;
			event.preventDefault();
			session.pointerY = event.clientY;
			follow();
			autoscroll();
		}

		function pointerup(event: PointerEvent) {
			const dragged = session && !session.keyboard && event.pointerId === session.pointer;
			release();
			if (!dragged) return;
			suppress = true;
			setTimeout(() => (suppress = false));
			void drop(event.type === 'pointerup');
		}

		function escape(event: KeyboardEvent) {
			if (event.key !== 'Escape' || !session || session.keyboard) return;
			event.preventDefault();
			event.stopPropagation();
			release();
			void drop(false);
		}

		function click(event: MouseEvent) {
			if (!suppress) return;
			suppress = false;
			event.preventDefault();
			event.stopPropagation();
		}

		function keydown(event: KeyboardEvent) {
			if (committing || (session && !session.keyboard)) return;
			const handle = handleOf(event.target);
			const item = handle && itemOf(handle);
			if (!item || !container.contains(item)) return;
			const list = session?.items ?? items();
			const name = labelOf(item);
			if (event.key === ' ' || event.key === 'Enter') {
				event.preventDefault();
				event.stopPropagation();
				if (!session) {
					if (options.disabled) return;
					begin(item, true, -1, 0);
					announce(`Picked up ${name}, position ${session!.from + 1} of ${list.length}. Use the arrow keys to move it, Space to drop it, or Escape to cancel.`);
				} else if (session.held === item) {
					announce(`Dropped ${name} at position ${session.to + 1} of ${list.length}.`);
					void drop(true);
				}
			} else if (session?.held === item && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
				event.preventDefault();
				event.stopPropagation();
				const to = Math.max(0, Math.min(list.length - 1, session.to + (event.key === 'ArrowUp' ? -1 : 1)));
				if (to === session.to) return;
				place(session, to);
				announce(`${name}, position ${to + 1} of ${list.length}.`);
			} else if (session?.held === item && event.key === 'Escape') {
				event.preventDefault();
				event.stopPropagation();
				announce(`Cancelled. ${name} is back at position ${session.from + 1}.`);
				void drop(false);
			}
		}

		function keyup(event: KeyboardEvent) {
			if (event.key === ' ' && handleOf(event.target)) event.preventDefault();
		}

		function focusout(event: FocusEvent) {
			if (!session?.keyboard || committing || !session.held.contains(event.target as Node) || session.held.contains(event.relatedTarget as Node | null)) return;
			announce(`Cancelled. ${labelOf(session.held)} is back at position ${session.from + 1}.`);
			void drop(false);
		}

		container.addEventListener('pointerdown', pointerdown);
		container.addEventListener('click', click, true);
		container.addEventListener('keydown', keydown);
		container.addEventListener('keyup', keyup);
		container.addEventListener('focusout', focusout);
		return () => {
			disposed = true;
			release();
			cancelAnimationFrame(frame);
			removeEventListener('keydown', escape, true);
			container.removeEventListener('pointerdown', pointerdown);
			container.removeEventListener('click', click, true);
			container.removeEventListener('keydown', keydown);
			container.removeEventListener('keyup', keyup);
			container.removeEventListener('focusout', focusout);
			observer?.disconnect();
			if (options.handle) for (const handle of container.querySelectorAll<HTMLElement>(options.handle)) handle.style.removeProperty('touch-action');
			restore();
			live?.remove();
			delete container.dataset.sorting;
		};
	};
}
