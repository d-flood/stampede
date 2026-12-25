<script lang="ts">
	import type { Item } from '#lib/device.svelte.ts';
	import { form } from '#lib/form.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Popover from '#lib/ui/Popover.svelte';
	import MessageIndex from './MessageIndex.svelte';
	import { literal, mark } from './landing.ts';
	import { onDestroy, untrack } from 'svelte';
	import { on } from 'svelte/events';
	import CaretDown from '~icons/ph/caret-down';
	import CaretUp from '~icons/ph/caret-up';

	let { items, scroller, reveal, floating = false }: { floating?: boolean; items: Item[]; scroller?: HTMLElement | null; reveal(item: number, land: (node: HTMLElement) => void): void } = $props();
	type Entry = { index: number; text: string };
	/** The Chat's own messages, apart from those of a Thread's earlier Sessions above them. */
	const OWN = '[data-user-message]:not([data-earlier] *)';
	let prevItems: Item[] = [];
	let prevMessages: Entry[] = [];
	const messages = $derived.by(() => {
		const list = items;
		// Fast path: tail append or last-item streaming update.
		if (prevItems.length > 0 && list.length >= prevItems.length && list[0] === prevItems[0]) {
			const sameBeforeLast = prevItems.length === 1 || list[prevItems.length - 2] === prevItems[prevItems.length - 2];
			const tailStart = list[prevItems.length - 1] === prevItems[prevItems.length - 1] ? prevItems.length : prevItems.length - 1;
			if (sameBeforeLast && (tailStart === prevItems.length || (prevItems.length > 1 && prevItems[prevItems.length - 1].kind !== 'user'))) {
				let changed = false;
				let next = prevMessages;
				for (let index = tailStart; index < list.length; index++) {
					const item = list[index];
					if (item.kind === 'user') {
						if (!changed) {
							next = prevMessages.slice();
							changed = true;
						}
						next.push({ index, text: item.text.trim() || `${item.images} attached image${item.images === 1 ? '' : 's'}` });
					}
				}
				prevItems = list;
				prevMessages = next;
				return next;
			}
		}
		const next: Entry[] = [];
		for (let index = 0; index < list.length; index++) {
			const item = list[index];
			if (item.kind === 'user') next.push({ index, text: item.text.trim() || `${item.images} attached image${item.images === 1 ? '' : 's'}` });
		}
		prevItems = list;
		prevMessages = next;
		return next;
	});
	let nav = $state<HTMLElement>();
	let current = $state<number>();
	let above = $state(false);
	let below = $state(false);
	let away = $state(false);
	let atTop = $state(false);
	let gutter = $state(0);
	let inset = 0;
	const phone = $derived(form() === 'phone');
	const position = $derived(messages.findIndex(({ index }) => index === current));
	let open = $state(false);
	const shown = $derived(open || (!atTop && away));
	const label = $derived(position < 0 ? `${messages.length} user messages` : `Message ${position + 1} of ${messages.length}: ${messages[position].text.slice(0, 100).split('\n')[0]}`);
	let clear: (() => void) | undefined;
	onDestroy(() => clear?.());

	function bottom() {
		return nav ? nav.offsetTop + nav.offsetHeight : 0;
	}

	function edge() {
		return floating ? (nav?.offsetParent ?? scroller!).getBoundingClientRect().top + bottom() : scroller!.getBoundingClientRect().top + inset;
	}

	/** Binary searches monotonically ordered user-message nodes for the last node with `top <= threshold` (or `<` when strict). */
	function findLastBefore(nodes: NodeListOf<HTMLElement>, threshold: number, strict = false): HTMLElement | undefined {
		let lo = 0;
		let hi = nodes.length - 1;
		let best = -1;
		while (lo <= hi) {
			const mid = (lo + hi) >> 1;
			const top = nodes[mid].getBoundingClientRect().top;
			if (strict ? top < threshold : top <= threshold) {
				best = mid;
				lo = mid + 1;
			} else {
				hi = mid - 1;
			}
		}
		return best >= 0 ? nodes[best] : undefined;
	}

	function findFirstAfter(nodes: NodeListOf<HTMLElement>, threshold: number): HTMLElement | undefined {
		let lo = 0;
		let hi = nodes.length - 1;
		let best = -1;
		while (lo <= hi) {
			const mid = (lo + hi) >> 1;
			if (nodes[mid].getBoundingClientRect().top > threshold) {
				best = mid;
				hi = mid - 1;
			} else {
				lo = mid + 1;
			}
		}
		return best >= 0 ? nodes[best] : undefined;
	}

	function hasUnrendered(nodes: NodeListOf<HTMLElement>) {
		const first = nodes.length ? Number(nodes[0].dataset.userMessage) : Infinity;
		return messages.length > 0 && messages[0].index < first;
	}

	function lastUnrendered(nodes: NodeListOf<HTMLElement>) {
		const first = nodes.length ? Number(nodes[0].dataset.userMessage) : Infinity;
		let lo = 0;
		let hi = messages.length - 1;
		let best = -1;
		while (lo <= hi) {
			const mid = (lo + hi) >> 1;
			if (messages[mid].index < first) {
				best = mid;
				lo = mid + 1;
			} else {
				hi = mid - 1;
			}
		}
		return best >= 0 ? messages[best] : undefined;
	}

	function update() {
		if (!scroller) return;
		const line = edge();
		const nodes = scroller.querySelectorAll<HTMLElement>(OWN);
		const at = findLastBefore(nodes, line + 2);
		current = at ? Number(at.dataset.userMessage) : undefined;
		const firstTop = nodes.length ? nodes[0].getBoundingClientRect().top : Infinity;
		const lastTop = nodes.length ? nodes[nodes.length - 1].getBoundingClientRect().top : -Infinity;
		above = (firstTop < line - 2 && scroller.scrollTop > 0) || hasUnrendered(nodes);
		below = lastTop > line + 2 && scroller.scrollTop < scroller.scrollHeight - scroller.clientHeight - 1;
		gutter = scroller.offsetWidth - scroller.clientWidth;
	}

	function watch(element: HTMLElement) {
		inset = parseFloat(getComputedStyle(element).paddingTop);
		let frame = 0;
		let lastCount = -1;
		let lastWidth = -1;
		let lastScrollTop = -1;
		const measure = () => {
			away = element.scrollTop < element.scrollHeight - element.clientHeight - 2;
			atTop = element.scrollTop < bottom();
		};
		const schedule = (fromResize = false) => {
			if (frame) return;
			frame = requestAnimationFrame(() => {
				frame = 0;
				measure();
				// Streaming grows the bottom turn while pinned: skip DOM queries when scrollTop, width, and message count didn't change.
				if (fromResize && !away && messages.length === lastCount && element.clientWidth === lastWidth && Math.abs(element.scrollTop - lastScrollTop) < 1 && below === false) {
					return;
				}
				lastCount = messages.length;
				lastWidth = element.clientWidth;
				lastScrollTop = element.scrollTop;
				update();
			});
		};
		const observer = new ResizeObserver(() => schedule(true));
		observer.observe(element);
		if (element.firstElementChild) observer.observe(element.firstElementChild);
		const off = on(element, 'scroll', () => {
			measure();
			schedule(false);
		});
		untrack(() => {
			measure();
			update();
			lastCount = messages.length;
			lastWidth = element.clientWidth;
			lastScrollTop = element.scrollTop;
		});
		return () => {
			cancelAnimationFrame(frame);
			observer.disconnect();
			off();
			away = false;
		};
	}

	function jump(node: HTMLElement, query = '') {
		if (!scroller) return;
		clear?.();
		if (query) node.querySelector('details.user')?.setAttribute('open', '');
		const marked = query ? mark(node, literal(query)) : undefined;
		const match = marked?.ranges[0]?.getBoundingClientRect();
		const top = node.getBoundingClientRect().top;
		scroller.scrollTop += (match ? Math.max(top, match.top - scroller.clientHeight / 3) : top) - edge();
		node.dataset.jumped = '';
		const timer = setTimeout(() => clear?.(), 1500);
		clear = () => {
			clearTimeout(timer);
			delete node.dataset.jumped;
			marked?.clear();
			clear = undefined;
		};
	}

	function step(direction: -1 | 1) {
		if (!scroller) return;
		const line = edge();
		const nodes = scroller.querySelectorAll<HTMLElement>(OWN);
		const target = direction < 0 ? findLastBefore(nodes, line - 2, true) : findFirstAfter(nodes, line + 2);
		const index = target ? Number(target.dataset.userMessage) : direction < 0 ? lastUnrendered(nodes)?.index : undefined;
		if (index !== undefined) reveal(index, jump);
	}
</script>

{#snippet picker()}
	<Popover bind:open label="Your messages" align="end" width="calc(var(--measure) * 2 / 3)" flush onopenautofocus={(event) => { if (phone) event.preventDefault(); }}>
		{#snippet trigger(props)}
			<Button {...props} variant="ghost" size="sm" aria-label={label} title="Search your messages">
				<span class="count">{position < 0 ? '–' : position + 1}/{messages.length}</span>
			</Button>
		{/snippet}
		<MessageIndex {messages} {current} onselect={(index, query) => {
			open = false;
			reveal(index, (node) => jump(node, query));
		}} />
	</Popover>
{/snippet}

{#if floating && messages.length && scroller}
	<nav bind:this={nav} aria-label="User messages" class="pill" class:shown style:--gutter="{gutter}px" inert={!shown} {@attach () => watch(scroller!)}>
		<IconButton label="Previous message" disabled={!above} onclick={() => step(-1)}><CaretUp /></IconButton>
		{@render picker()}
		<IconButton label="Next message" disabled={!below} onclick={() => step(1)}><CaretDown /></IconButton>
	</nav>
{:else if !floating && messages.length > 1 && scroller}
	<nav aria-label="User messages" class="controls" {@attach () => watch(scroller!)}>
		{@render picker()}
		<span class="steps">
			<IconButton label="Previous message" title="Previous message" disabled={!above} onclick={() => step(-1)}><CaretUp /></IconButton>
			<IconButton label="Next message" title="Next message" disabled={!below} onclick={() => step(1)}><CaretDown /></IconButton>
		</span>
	</nav>
{/if}

<style>
	.controls { display: flex; flex: none; align-items: center; }
	.steps { display: contents; }
	@container (width < 26rem) { .steps { display: none; } }
	.count { font-variant-numeric: tabular-nums; }
	.pill { position: absolute; z-index: 2; top: var(--space-2); right: calc(var(--gutter) + var(--space-2)); display: flex; align-items: center; border: var(--border-width) solid var(--border); border-radius: var(--radius-pill); background: var(--color-bg); box-shadow: var(--shadow-float); opacity: 0; transform: translateY(calc(-1 * var(--space-2))); pointer-events: none; transition: transform var(--dur-med) ease, opacity var(--dur-med) ease; }
	.pill.shown { opacity: 1; transform: none; pointer-events: auto; }
	.pill :global(button) { min-width: var(--target-min); border-radius: var(--radius-pill); }
</style>
