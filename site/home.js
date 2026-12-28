import { $, $$, FRAMES, STRIDE, clamp, os, pose, still } from './dino.js';

const ease = (x) => x * x * (3 - 2 * x);
const mix = (a, b, t) => a + (b - a) * t;

/* Scenery */
const day = { far: '#a9d3cb', mid: '#74b3a5', near: '#3f8e80', ground: '#2b7467', path: '#f4e3bc', stars: 0 };
const skies = {
	hero: { ...day, a: '#9fd3e2', b: '#eef4e2', sun: [76, 13], low: [70, 49], moon: [90, 120] },
	ask: { ...day, a: '#9ed4e6', b: '#e9f3e6', sun: [32, 9], low: [70, 60], moon: [90, 120] },
	choose: { ...day, a: '#90cfe8', b: '#def1ef', sun: [33, 8], low: [56, 58], moon: [90, 120] },
	lunch: { ...day, a: '#86cbe8', b: '#d6eef2', sun: [38, 9], low: [2, 58], moon: [90, 120] },
	second: { far: '#e79f86', mid: '#c07173', near: '#8a4f6a', ground: '#5f3a5c', path: '#f3cba0', stars: 0, a: '#f6d3a0', b: '#f4a57f', sun: [26, 59], low: [8, 62], moon: [90, 120], via: { far: '#d6c8a4', mid: '#aca688', near: '#728070', ground: '#4b5f60', path: '#f5dcb0', stars: 0, a: '#cfe1d2', b: '#f9e7b8' } },
	night: { far: '#21406b', mid: '#1a3157', near: '#152748', ground: '#0f1c39', path: '#46548a', stars: 1, a: '#121a40', b: '#27586e', sun: [24, 125], low: [8, 125], moon: [24, 7], via: { far: '#94648c', mid: '#6d4a7a', near: '#4d3562', ground: '#352a52', path: '#ad8c9f', stars: 0.2, a: '#76588f', b: '#e18d86' } },
	dawn: { far: '#cfbfdd', mid: '#a7a3cd', near: '#6d85b0', ground: '#3d6888', path: '#f8e4ce', stars: 0, a: '#cbd2f0', b: '#fbdcc6', sun: [70, 44], low: [66, 50], moon: [18, -40] },
};
const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const blend = (a, b, t) => {
	const to = rgb(b);
	return `rgb(${rgb(a).map((v, i) => Math.round(mix(v, to[i], t)))})`;
};

function random(seed) {
	return () => ((seed = (seed * 16807) % 2147483647) - 1) / 2147483646;
}
const TILE = 1800;
function tiled(shapes, height, color) {
	const copies = [0, 1, 2].map((i) => `<g transform="translate(${i * TILE})">${shapes}</g>`).join('');
	return `<svg width="${TILE * 3}" height="${height}" viewBox="0 0 ${TILE * 3} ${height}" fill="var(--${color})">${copies}</svg>`;
}
function peaks(seed, count, height, spread) {
	const next = random(seed);
	let shapes = '';
	for (let i = 0; i < count; i++) {
		const x = ((i + 0.2 + next() * 0.6) * TILE) / count;
		const top = height * next() * 0.55;
		const half = (TILE / count) * (spread + next() * 0.35);
		const lean = half * (0.1 + next() * 0.22);
		for (const at of [x, x - TILE, x + TILE]) {
			const y = (part) => mix(top, height, part);
			shapes += `<path d="M${at - half} ${height} ${at} ${top} ${at + half} ${height}Z"/>`;
			shapes += `<path fill="#fff" fill-opacity=".16" d="M${at} ${top} ${at - half} ${height} ${at - half * 0.45} ${height} ${at - lean * 0.4} ${y(0.45)}Z"/>`;
			shapes += `<path fill="#101a3c" fill-opacity=".09" d="M${at} ${top} ${at + lean} ${y(0.5)} ${at + lean * 0.3} ${height} ${at + half} ${height}Z"/>`;
		}
	}
	return shapes;
}
function pines(seed, count, height) {
	const next = random(seed);
	let shapes = '';
	for (let i = 0; i < count; i++) {
		if (next() < 0.25) continue;
		const x = 40 + ((i + next() * 0.7) * (TILE - 80)) / count;
		const h = height * (0.42 + next() * 0.55);
		const w = h * 0.24;
		const y = (part) => height - h * (1 - part);
		shapes += `<path d="M${x} ${y(0)} ${x + w * 0.6} ${y(0.4)} ${x + w * 0.36} ${y(0.4)} ${x + w * 0.85} ${y(0.7)} ${x + w * 0.5} ${y(0.7)} ${x + w} ${height}H${x - w}L${x - w * 0.5} ${y(0.7)} ${x - w * 0.85} ${y(0.7)} ${x - w * 0.36} ${y(0.4)} ${x - w * 0.6} ${y(0.4)}Z"/>`;
		shapes += `<path fill="#fff" fill-opacity=".13" d="M${x} ${y(0)}V${height}H${x - w}L${x - w * 0.5} ${y(0.7)} ${x - w * 0.85} ${y(0.7)} ${x - w * 0.36} ${y(0.4)} ${x - w * 0.6} ${y(0.4)}Z"/>`;
	}
	return shapes;
}
const layers = [
	[$('.far'), 0.05],
	[$('.mid'), 0.14],
	[$('.near'), 0.55],
];
function plant() {
	const size = clamp(innerHeight / 900, 0.55, 1.2);
	const [far, mid, near] = [320, 205, 105].map((n) => Math.round(n * size));
	$('.far').innerHTML = tiled(peaks(41, 6, far, 0.62), far, 'far');
	$('.mid').innerHTML = tiled(peaks(97, 8, mid, 0.68), mid, 'mid');
	$('.near').innerHTML = tiled(pines(23, 26, near), near, 'near');
}
{
	const next = random(77);
	$('.stars').innerHTML = Array.from({ length: 46 }, () => {
		const size = 4 + next() ** 3 * 17;
		return `<i style="left:${next() * 100}%;top:${next() * 58}%;width:${size}px;height:${size}px"></i>`;
	}).join('');
	const point = (i, r) => `${Math.cos((i * Math.PI) / 8) * r} ${Math.sin((i * Math.PI) / 8) * r}`;
	$('.sun').innerHTML = Array.from({ length: 16 }, (_, i) => `<path fill="${i % 2 ? '#ffc94d' : '#ffb52e'}" d="M0 0 ${point(i, i % 2 ? 42 : 56)} ${point(i + 1, i % 2 ? 56 : 42)}Z"/>`).join('');
}

/* Dinosaurs */
const journey = $('.journey');
const lead = $('.lead');
const second = $('.second');
const dashes = $('.path i');
const stops = $$('[data-stop]').map((element) => ({ element, sky: skies[element.dataset.stop] }));
let road = scrollY * 0.8;
let slack = 0;
let phase = 0;
let facing = 1;
let entrance = still.matches || scrollY > 50 ? 1 : 0;
let lastX;
let lastFrame = 0;
let restedAt = 0;
let lastScroll = scrollY;
let queued = false;

function wake() {
	if (!queued) {
		queued = true;
		requestAnimationFrame(tick);
	}
}
function tick(now) {
	queued = false;
	const elapsed = Math.min(50, now - lastFrame);
	lastFrame = now;
	const width = document.documentElement.clientWidth;
	const height = innerHeight;
	if (scrollY !== lastScroll) {
		lastScroll = scrollY;
		restedAt = now;
	}

	const middle = scrollY + height / 2;
	const centers = stops.map(({ element }) => element.offsetTop + element.offsetHeight / 2);
	let i = 0;
	while (i < stops.length - 2 && middle > centers[i + 1]) i++;
	const along = clamp((middle - centers[i]) / (centers[i + 1] - centers[i]));
	const from = stops[i].sky;
	const to = stops[i + 1].sky;
	const t = ease(clamp((along - 0.3) / 0.4));
	const style = journey.style;
	const [first, last, part] = !to.via ? [from, to, t] : t < 0.5 ? [from, to.via, t * 2] : [to.via, to, t * 2 - 1];
	style.setProperty('--sky-a', blend(first.a, last.a, part));
	style.setProperty('--sky-b', blend(first.b, last.b, part));
	for (const name of ['far', 'mid', 'near', 'ground', 'path']) style.setProperty(`--${name}`, blend(first[name], last[name], part));
	style.setProperty('--stars', mix(first.stars, last.stars, part));
	for (const name of ['sun', 'moon']) {
		const place = name === 'sun' && width < 760 ? 'low' : name;
		const [x, y] = from[place].map((v, k) => mix(v, to[place][k], ease(along)));
		$(`.${name}`).style.transform = `translate(${(x / 100) * width}px, ${(y / 100) * height}px)`;
	}

	const goal = scrollY * 0.8 + slack;
	const previous = road;
	road += (goal - road) * (1 - Math.exp(-elapsed / 70));
	const small = width < 760;
	const back = ease(clamp(scrollY / (height * 0.95)));
	const size = small ? mix(width * 0.86, width * 0.5, back) : mix(Math.min(width * 0.47, height * 0.74), Math.min(width * 0.27, height * 0.42), back);
	const step = STRIDE * size;
	const resting = now - restedAt > 140 && Math.abs(goal - road) < 1.5;
	if (entrance < 1) entrance = Math.min(1, entrance + elapsed / 2100);
	const arrive = (1 - (1 - entrance) ** 2) - 1;
	if (resting && entrance === 1 && !still.matches) {
		const rest = 0.5 - (phase % 0.5);
		if (rest > 0.02 && rest < 0.49) {
			const nudge = Math.min(rest, elapsed / 1300) * step * facing;
			road += nudge;
			slack += nudge;
		}
	}
	const x = mix(small ? width * 0.07 : width * 0.49, small ? -width * 0.03 : width * 0.05, back) + arrive * width;
	const travelled = road - previous + (lastX === undefined ? 0 : x - lastX);
	lastX = x;
	if (Math.abs(travelled) > 0.4) facing = Math.sign(travelled);
	if (!still.matches) phase += Math.abs(travelled) / step;
	const shown = still.matches ? 0 : phase;

	lead.style.setProperty('--w', `${size}px`);
	lead.style.transform = `translateX(${x}px) scaleX(${facing})`;
	pose(lead, shown);

	const position = i + along;
	const join = ease(clamp((position - 3.3) / 0.6)) * (1 - ease(clamp((position - 4.35) / 0.5)));
	const other = size * 0.74;
	second.style.setProperty('--w', `${other}px`);
	const beside = small ? width * 0.45 : width * 0.05 + size * 1.02;
	second.style.transform = `translateX(${mix(position > 4.2 ? width * 1.1 : -other * 1.2, beside, join)}px) scaleX(${facing})`;
	if (position > 2) second.style.setProperty('--sheet', 'url(img/dino-teal.webp)');
	pose(second, shown * 1.35 + 0.3);

	const ground = still.matches ? 0 : road;
	dashes.style.transform = `translateX(${-(((ground % 200) + 200) % 200)}px)`;
	for (const [element, speed] of layers) element.style.transform = `translateX(${-((((ground * speed) % TILE) + TILE) % TILE)}px)`;

	const settling = !still.matches && 0.5 - (phase % 0.5) > 0.02 && phase % 0.5 > 0.01;
	if (entrance < 1 || Math.abs(goal - road) > 0.5 || now - restedAt < 200 || settling) wake();
}
addEventListener('scroll', wake, { passive: true });
addEventListener('resize', () => {
	plant();
	wake();
});
still.addEventListener('change', wake);
plant();
wake();

/* What happens if */
const answers = {
	window: 'Everything carries on. Open Stampede again and you’re right where you left off.',
	signal: 'Nothing stops, because the work was never on your phone. It catches up when you’re back online.',
	update: 'Most work carries on through the restart. If something would be cut off, Stampede warns you first.',
	sleep: 'This one does stop things. Work waits until the computer wakes, so for overnight jobs, set it to stay awake.',
};
const diagram = $('.diagram');
const mini = $('.mini');
function suppose(name) {
	diagram.dataset.state = name;
	$('.answer').textContent = answers[name];
	for (const button of $$('.choices button')) button.setAttribute('aria-pressed', button.dataset.if === name);
}
for (const button of $$('.choices button')) button.addEventListener('click', () => suppose(button.dataset.if));
suppose('window');
let visible = false;
let timer;
function jog() {
	clearInterval(timer);
	if (!visible || still.matches) return pose(mini, 0);
	let frame = 0;
	timer = setInterval(() => {
		if (diagram.dataset.state !== 'sleep') pose(mini, ++frame / FRAMES);
	}, 62);
}
new IntersectionObserver(([entry]) => {
	visible = entry.isIntersecting;
	jog();
}).observe(diagram);
still.addEventListener('change', jog);

/* Feature tabs */
const tabs = $$('[role=tab]');
const shown = $('#shown img');
function show(tab, focus) {
	for (const other of tabs) {
		other.setAttribute('aria-selected', other === tab);
		other.tabIndex = other === tab ? 0 : -1;
	}
	const { shot } = tab.dataset;
	shown.srcset = `img/${shot}-800.webp 800w, img/${shot}.webp 1600w`;
	shown.src = `img/${shot}.webp`;
	shown.alt = tab.dataset.alt;
	$('#shown').setAttribute('aria-labelledby', tab.id);
	if (focus) tab.focus();
}
tabs.forEach((tab, i) => {
	tab.addEventListener('click', () => show(tab));
	tab.addEventListener('keydown', (event) => {
		const move = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[event.key];
		if (!move) return;
		event.preventDefault();
		show(tabs[(i + move + tabs.length) % tabs.length], true);
	});
});

if (os) $('[data-get]').textContent = `Download for ${{ windows: 'Windows', mac: 'Mac', linux: 'Linux' }[os]}`;
