export const $ = (selector, root = document) => root.querySelector(selector);
export const $$ = (selector, root = document) => [...root.querySelectorAll(selector)];
export const clamp = (x, low = 0, high = 1) => Math.min(high, Math.max(low, x));
export const still = matchMedia('(prefers-reduced-motion: reduce)');

const agent = navigator.userAgent;
export const phone = /Android|iPhone|iPad/.test(agent);
export const os = phone ? null : /Windows/.test(agent) ? 'windows' : /Mac/.test(agent) ? 'mac' : /Linux/.test(agent) ? 'linux' : null;

export const STRIDE = 0.583;
export const FRAMES = 16;
export function pose(element, phase) {
	const frame = Math.floor((((phase % 1) + 1) % 1) * FRAMES);
	element.style.backgroundPosition = `${((frame % 4) / 3) * 100}% ${(Math.floor(frame / 4) / 3) * 100}%`;
}

const herd = ['violet', 'gold', 'teal', 'blue', 'orange'].map((color, i) => {
	const element = document.createElement('div');
	element.className = 'dino';
	$('.herd').append(element);
	return { element, color, size: [0.15, 0.17, 0.14, 0.18, 0.22][i], at: [0.02, 0.19, 0.38, 0.54, 0.73][i], offset: i * 0.23 };
});

new IntersectionObserver(
	([entry], observer) => {
		if (!entry.isIntersecting) return;
		observer.disconnect();
		for (const { element, color } of herd) element.style.setProperty('--sheet', `url(img/dino-${color}.webp)`);
	},
	{ rootMargin: '800px' },
).observe($('.herd'));

let queued = false;
function run() {
	queued = false;
	const width = document.documentElement.clientWidth;
	const height = innerHeight;
	const box = $('.herd').getBoundingClientRect();
	if (box.top < height) {
		const enter = still.matches ? 1 : clamp((height - box.top) / Math.max(1, $('footer').offsetHeight));
		for (const { element, size, at, offset } of herd) {
			const w = Math.max(width * size, 84 * (size / 0.18));
			const shift = (enter - 1) * width * 0.75;
			element.style.width = `${w}px`;
			element.style.transform = `translateX(${at * width + shift}px)`;
			pose(element, still.matches ? offset : shift / (STRIDE * w) + offset);
		}
	}
}
function wake() {
	if (!queued) {
		queued = true;
		requestAnimationFrame(run);
	}
}
addEventListener('scroll', wake, { passive: true });
addEventListener('resize', wake);
still.addEventListener('change', wake);
wake();
