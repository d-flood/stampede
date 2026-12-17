export const RELAY_STEP = 325;
// Every frame redraws the area spanning all marks, so 30 fps halves the GPU work of a 60 Hz screen.
// Waking 2 ms early catches the screen refresh due at 1/30 s.
const WAIT = 1000 / 30 - 2;

export type Frame = (now: number, reset?: boolean) => void;

const entries = new Map<Element, Frame>();
const themeListeners = new Set<() => void>();
const visible = new Set<Element>();
let timer: ReturnType<typeof setTimeout> | undefined;
let frame = 0;
let observer: IntersectionObserver | undefined;
let themeObserver: MutationObserver | undefined;
let reduced = false;
let listening = false;

function isReduced(): boolean {
	if (typeof document !== 'undefined') {
		const pulse = document.documentElement.style.getPropertyValue('--pulse').trim();
		if (pulse === 'infinite') return false;
		if (pulse === '0') return true;
	}
	return typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)').matches : false;
}

export function easeInOut(t: number): number {
	return t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t);
}

export function pulseOpacity(now: number, period = 5 * RELAY_STEP, min = 0.3): number {
	const phase = (now % period) / period;
	const wave = phase < 0.5 ? easeInOut(phase * 2) : easeInOut((1 - phase) * 2);
	return 1 - (1 - min) * wave;
}

function tick(now: number) {
	for (const element of visible) entries.get(element)?.(now, false);
	timer = setTimeout(() => (frame = requestAnimationFrame(tick)), WAIT);
}

function sync() {
	reduced = isReduced();
	const active = visible.size > 0 && !reduced && (typeof document === 'undefined' || !document.hidden);
	for (const element of entries.keys()) {
		if (active && visible.has(element)) element.setAttribute('data-animated', '');
		else element.removeAttribute('data-animated');
	}
	if (active) {
		frame ||= requestAnimationFrame(tick);
	} else if (frame) {
		clearTimeout(timer);
		cancelAnimationFrame(frame);
		frame = 0;
	}
}

function ensureListeners() {
	if (listening || typeof window === 'undefined') return;
	listening = true;
	reduced = isReduced();
	document.addEventListener('visibilitychange', sync);
	if (typeof matchMedia === 'function') {
		const query = matchMedia('(prefers-reduced-motion: reduce)');
		const onMotion = () => {
			reduced = isReduced();
			if (reduced) {
				for (const draw of entries.values()) draw(0, true);
			}
			sync();
		};
		query.addEventListener('change', onMotion);
	}
	if (typeof MutationObserver === 'function') {
		themeObserver = new MutationObserver(() => {
			reduced = isReduced();
			for (const notify of themeListeners) notify();
			const now = reduced ? 0 : performance.now();
			for (const element of visible) entries.get(element)?.(now, reduced);
			sync();
		});
		themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['style', 'data-scheme', 'class'] });
	}
	if (typeof IntersectionObserver === 'function') {
		observer = new IntersectionObserver((records) => {
			reduced = isReduced();
			let changed = false;
			for (const record of records) {
				if (!entries.has(record.target)) continue;
				if (record.isIntersecting) {
					if (!visible.has(record.target)) {
						visible.add(record.target);
						entries.get(record.target)?.(reduced ? 0 : performance.now(), reduced);
						changed = true;
					}
				} else if (visible.delete(record.target)) {
					record.target.removeAttribute('data-animated');
					changed = true;
				}
			}
			if (changed) sync();
		});
	}
}

/** Registers a status mark on the shared frame clock; draws only while visible and motion is enabled. */
export function animate(element: Element, draw: Frame, onTheme?: () => void): () => void {
	ensureListeners();
	reduced = isReduced();
	entries.set(element, draw);
	if (onTheme) themeListeners.add(onTheme);
	if (reduced) draw(0, true);
	if (observer) {
		observer.observe(element);
	} else {
		visible.add(element);
		sync();
	}
	return () => {
		observer?.unobserve(element);
		entries.delete(element);
		if (onTheme) themeListeners.delete(onTheme);
		visible.delete(element);
		element.removeAttribute('data-animated');
		sync();
	};
}
