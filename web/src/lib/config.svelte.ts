import type { ITheme } from 'ghostty-web';
import { ready, toolkit } from '#lib/toolkit.svelte.ts';
import { hostInfo, projectHost } from '#lib/host-info.svelte.ts';
import { supports } from '#lib/host-features.ts';
import type { Edition } from '#lib/paths.ts';
import { isDark } from '#lib/scheme.svelte.ts';
import { loadSidebarPreferences } from '#lib/sidebar.svelte.ts';
import { loadTextSizes, textSize } from '#lib/typography.svelte.ts';

export type Palette = {
	name: string | null;
	background: string;
	foreground: string;
	palette: string[];
	cursor: string;
	cursorText: string;
	selectionBackground: string;
	selectionForeground: string;
};
type ThemeResponse = { name: string | null; light: Palette; dark: Palette };
type Font = { family: string; faces: { url: string; weight: string; style: string; stretch: string }[] };
type EditorSettings = { keymap: 'standard' | 'vim' };
type Keybar = { extra: string[] };

export type Appearance = { theme: ITheme; fontFamily: string; fontSize: number; scrollback: number };
export type FontRole = 'ui' | 'chat' | 'code';
export type Agent = 'claude-code' | 'codex' | 'copilot' | 'antigravity' | 'opencode';
export { agentNames } from '#lib/chat/sessions.ts';
export type Rig = { name: string; agent: Agent; shortcut?: string; model?: string; effort?: string; speed?: string; ultracode?: string; mode?: string; disabled_tools?: string[] };
export type Template = { name: string; description: string };
export type Mode = { value: string; label: string; available: boolean };
export type Clip = { name: string; text: string };
export type ProjectLocation = { path: string; found: boolean };

let revision = $state(0);
let faces: FontFace[] = [];
const roleFaces: Record<FontRole, FontFace[]> = { ui: [], chat: [], code: [] };
export const fontVariables: Record<FontRole, string> = { ui: '--font-ui', chat: '--font-chat', code: '--font-mono' };
export const fontNames: Record<FontRole, string> = { ui: 'UI font', chat: 'Chat font', code: 'Code font' };
const generics: Record<FontRole, string> = { ui: 'sans-serif', chat: 'serif', code: 'monospace' };
let configured = $state.raw<Rig[]>([]);
let offered = $state.raw<Template[]>([]);
let kept = $state.raw<Clip[]>([]);
let chord = $state('ctrl+;');
let extras = $state.raw<string[]>([]);
let scrollback = $state(10_000);
let named = $state<string | null>(null);
let chosenEdition = $state<Edition>('stampede');
let locations = $state.raw<ProjectLocation[]>([]);
let fetching = $state(true);
let checking = $state(true);
let committer = $state<string | null>(null);
let instructions = $state('');
type IconSettings = { rig: string | null; instructions: string; automatic: boolean };
let icons = $state.raw<IconSettings>({ rig: null, instructions: '', automatic: false });
let offeredModes = $state.raw<Partial<Record<Agent, Mode[]>>>({});
let savedTheme: ThemeResponse | undefined;
let previewing = false;
const savedFonts: Record<FontRole, Font | null> = { ui: null, chat: null, code: null };
let previewingFont: FontRole | null = null;

export const editor = $state<EditorSettings>({ keymap: 'standard' });
export const selectedTheme = $state<{ name: string | null; light: string | null; dark: string | null }>({ name: null, light: null, dark: null });
export const fonts = $state<Record<FontRole, string | null>>({ ui: null, chat: null, code: null });
export const defaultFonts = $state<Record<FontRole, string>>({ ui: 'Fira Sans', chat: 'Literata', code: 'JetBrains Mono' });

async function get<T>(path: string): Promise<T> {
	const response = await fetch(path);
	if (!response.ok) throw new Error(`${path}: ${response.status}`);
	return response.json();
}

type ConfigBundle = {
	hostName: string | null;
	projectLocations: ProjectLocation[];
	theme: ThemeResponse;
	font: Font;
	fonts: Record<FontRole, Font | null>;
	editor: EditorSettings;
	leader: string;
	keybar: Keybar;
	scrollback: number;
	templates: Template[];
	commitRig: string | null;
	commitInstructions: string;
	modes: Record<Agent, Mode[]>;
	clips: Clip[];
	autoFetch: boolean;
	updateCheck: boolean;
	iconSettings: IconSettings;
};

function fetchConfig() {
	return Promise.all([
		get<ConfigBundle>('/api/config'),
		get<Edition>('/api/edition'),
		get<Rig[]>('/api/rigs')
	]);
}

// The first load starts with this module, so its requests overlap the download of the page code.
let startup: ReturnType<typeof fetchConfig> | undefined = fetchConfig();
// A fast failure can precede the page loader, which awaits the original rejection.
startup.catch(() => {});

export async function loadConfig() {
	loadTextSizes();
	loadSidebarPreferences();
	const responses = startup ?? fetchConfig();
	startup = undefined;
	const [bundle, savedEdition, rigs] = await responses;
	named = bundle.hostName;
	chosenEdition = savedEdition;
	locations = bundle.projectLocations;
	fetching = bundle.autoFetch;
	checking = bundle.updateCheck;
	committer = bundle.commitRig;
	instructions = bundle.commitInstructions;
	icons = bundle.iconSettings;
	offeredModes = bundle.modes;
	editor.keymap = bundle.editor.keymap;
	chord = bundle.leader;
	extras = bundle.keybar.extra;
	scrollback = bundle.scrollback;
	keepTheme(bundle.theme);
	faces = register(faces, bundle.font);
	defaultFonts.code = bundle.font.family;
	keepFont('ui', bundle.fonts.ui);
	keepFont('chat', bundle.fonts.chat);
	keepFont('code', bundle.fonts.code);
	configured = rigs;
	offered = bundle.templates;
	kept = bundle.clips;
	revision++;
}

function register(previous: FontFace[], font: Font | null) {
	for (const face of previous) document.fonts.delete(face);
	const added = font ? font.faces.map(({ url, weight, style, stretch }) => new FontFace(font.family, `url("${url}")`, { weight, style, stretch })) : [];
	for (const face of added) document.fonts.add(face);
	return added;
}

function applyFont(role: FontRole, font: Font | null) {
	roleFaces[role] = register(roleFaces[role], font);
	const family = font?.family ?? (role === 'code' ? defaultFonts.code : null);
	const style = document.documentElement.style;
	if (family) style.setProperty(fontVariables[role], `"${family}", "Symbols Nerd Font Mono", ${generics[role]}`);
	else style.removeProperty(fontVariables[role]);
	revision++;
}

function keepFont(role: FontRole, font: Font | null) {
	savedFonts[role] = font;
	fonts[role] = font?.family ?? null;
	if (previewingFont !== role) applyFont(role, font);
}

export async function selectFont(role: FontRole, family: string | null) {
	const response = await fetch(`/api/font-choice/${role}`, {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(family)
	});
	if (!response.ok) throw new Error(await response.text());
	keepFont(role, await response.json());
}

export function beginFontPreview(role: FontRole) {
	previewingFont = role;
	return preview(
		(family: string | null) => (family === null ? Promise.resolve(null) : get<Font>(`/api/fonts/${encodeURIComponent(family)}`)),
		(font: Font | null) => applyFont(role, font),
		() => {
			previewingFont = null;
			applyFont(role, savedFonts[role]);
		}
	);
}

function keepTheme(theme: ThemeResponse) {
	savedTheme = theme;
	selectedTheme.name = theme.name;
	selectedTheme.light = theme.light.name;
	selectedTheme.dark = theme.dark.name;
	if (!previewing) applyTheme(theme);
}

export function themeLabel(): string {
	const { light, dark } = selectedTheme;
	return light === dark ? (light ?? 'Default') : `Light: ${light} · Dark: ${dark}`;
}

function linear(hex: string): number[] {
	return [1, 3, 5].map((i) => {
		const c = parseInt(hex.slice(i, i + 2), 16) / 255;
		return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
	});
}

function luminance(hex: string): number {
	const [r, g, b] = linear(hex);
	return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function oklab(hex: string): number[] {
	const [r, g, b] = linear(hex);
	const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
	const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
	const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
	return [
		0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
		1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
		0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s
	];
}

// Matches CSS color-mix(in oklab, a weight, b).
function mix(a: string, b: string, weight: number): string {
	const [x, y] = [oklab(a), oklab(b)];
	const [L, A, B] = x.map((value, i) => value * weight + y[i] * (1 - weight));
	const l = (L + 0.3963377774 * A + 0.2158037573 * B) ** 3;
	const m = (L - 0.1055613458 * A - 0.0638541728 * B) ** 3;
	const s = (L - 0.0894841775 * A - 1.291485548 * B) ** 3;
	const rgb = [
		4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
		-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
		-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s
	];
	return hex(rgb);
}

function hex(rgb: number[]): string {
	return `#${rgb
		.map((c) => {
			const encoded = c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055;
			return Math.round(Math.min(1, Math.max(0, encoded)) * 255).toString(16).padStart(2, '0');
		})
		.join('')}`;
}

// Matches CSS color-mix(in lab, a weight, b): CIE Lab under D50, as CSS defines it.
function mixLab(a: string, b: string, weight: number): string {
	const white = [0.96422, 1, 0.82521];
	const epsilon = 216 / 24389;
	const kappa = 24389 / 27;
	const lab = (hex: string) => {
		const [r, g, bl] = linear(hex);
		const d65 = [0.4123908 * r + 0.3575843 * g + 0.1804808 * bl, 0.212639 * r + 0.7151687 * g + 0.0721923 * bl, 0.0193308 * r + 0.1191948 * g + 0.9505322 * bl];
		const d50 = [
			1.0479298208 * d65[0] + 0.0229467933 * d65[1] - 0.0501922295 * d65[2],
			0.0296278157 * d65[0] + 0.9904344846 * d65[1] - 0.017073825 * d65[2],
			-0.0092430582 * d65[0] + 0.0150551449 * d65[1] + 0.75187429 * d65[2]
		];
		const [fx, fy, fz] = d50.map((value, i) => (value / white[i] > epsilon ? Math.cbrt(value / white[i]) : (kappa * (value / white[i]) + 16) / 116));
		return [116 * fy - 16, 500 * (fx - fy), 200 * (fy - fz)];
	};
	const [x, y] = [lab(a), lab(b)];
	const [L, A, B] = x.map((value, i) => value * weight + y[i] * (1 - weight));
	const fy = (L + 16) / 116;
	const [fx, fz] = [fy + A / 500, fy - B / 200];
	const d50 = [fx ** 3 > epsilon ? fx ** 3 : (116 * fx - 16) / kappa, L > kappa * epsilon ? fy ** 3 : L / kappa, fz ** 3 > epsilon ? fz ** 3 : (116 * fz - 16) / kappa].map((value, i) => value * white[i]);
	const d65 = [
		0.9554734527 * d50[0] - 0.0230985369 * d50[1] + 0.0632593087 * d50[2],
		-0.028369707 * d50[0] + 1.009995458 * d50[1] + 0.021041399 * d50[2],
		0.0123140017 * d50[0] - 0.0205076964 * d50[1] + 1.3303659366 * d50[2]
	];
	return hex([
		3.2409699 * d65[0] - 1.5373832 * d65[1] - 0.4986108 * d65[2],
		-0.9692436 * d65[0] + 1.8759675 * d65[1] + 0.0415551 * d65[2],
		0.0556301 * d65[0] - 0.203977 * d65[1] + 1.0569715 * d65[2]
	]);
}

function contrast(a: string, b: string): number {
	const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x);
	return (light + 0.05) / (dark + 0.05);
}

// Inverting themes rely on selection-foreground, which the editor can't apply over syntax colors, so tint instead.
function editorSelection({ foreground, background, selectionBackground }: Palette): string {
	return contrast(foreground, selectionBackground) < 3
		? `color-mix(in oklab, ${selectionBackground} 30%, ${background})`
		: selectionBackground;
}

function mutedText({ foreground, background }: Palette, scheme: 'light' | 'dark'): string {
	const surface = mixLab(background, foreground, scheme === 'light' ? 0.95 : 0.96);
	const readable = (color: string) => contrast(color, background) >= 4.5 && contrast(color, surface) >= 4.5;
	for (let percent = scheme === 'light' ? 70 : 78; percent < 100; percent++) {
		const muted = mix(foreground, background, percent / 100);
		if (readable(muted)) return muted;
	}
	const extreme = ['#000000', '#ffffff'].reduce((best, color) =>
		Math.min(contrast(color, background), contrast(color, surface)) > Math.min(contrast(best, background), contrast(best, surface)) ? color : best
	);
	for (let percent = 0; percent < 100; percent++) {
		const muted = mix(extreme, foreground, percent / 100);
		if (readable(muted)) return muted;
	}
	return extreme;
}

export function applyTheme(theme: ThemeResponse) {
	const style = document.documentElement.style;
	for (const scheme of ['light', 'dark'] as const) {
		const palette = theme[scheme];
		style.setProperty(`--${scheme}-bg`, palette.background);
		style.setProperty(`--${scheme}-fg`, palette.foreground);
		palette.palette.forEach((color, n) => style.setProperty(`--${scheme}-ansi-${n}`, color));
		style.setProperty(`--${scheme}-cursor`, palette.cursor);
		style.setProperty(`--${scheme}-selection-bg`, palette.selectionBackground);
		style.setProperty(`--${scheme}-selection-fg`, palette.selectionForeground);
		style.setProperty(`--${scheme}-editor-selection`, editorSelection(palette));
		style.setProperty(`--${scheme}-muted-fg`, mutedText(palette, scheme));
	}
	revision++;
}

export async function selectTheme(name: string) {
	const response = await fetch('/api/theme', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(name)
	});
	if (!response.ok) throw new Error(await response.text());
	keepTheme(await response.json());
}

export function hostName(): string | null {
	return named;
}

export async function saveHostName(name: string | null) {
	const response = await fetch('/api/host-name', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(name)
	});
	if (!response.ok) throw new Error(await response.text());
	named = await response.json();
}

export function edition(): Edition {
	return chosenEdition;
}

export async function saveEdition(value: Edition) {
	const response = await fetch('/api/edition', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(value)
	});
	if (!response.ok) throw new Error(await response.text());
	chosenEdition = await response.json();
}

export function projectLocations(): ProjectLocation[] {
	return locations;
}

export async function saveProjectLocations(paths: string[]) {
	const response = await fetch('/api/project-locations', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(paths)
	});
	if (!response.ok) throw new Error(await response.text());
	locations = await response.json();
}

export function autoFetch(): boolean {
	return fetching;
}

export async function saveAutoFetch(on: boolean) {
	const response = await fetch('/api/auto-fetch', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(on)
	});
	if (!response.ok) throw new Error(await response.text());
	fetching = await response.json();
}

export function updateCheck(): boolean {
	return checking;
}

export async function saveUpdateCheck(on: boolean) {
	const response = await fetch('/api/update-check', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(on)
	});
	if (!response.ok) throw new Error(await response.text());
	checking = await response.json();
}

export function beginThemePreview() {
	previewing = true;
	return preview(
		(name: string) => get<ThemeResponse>(`/api/themes/${encodeURIComponent(name)}`),
		applyTheme,
		() => {
			previewing = false;
			if (savedTheme) applyTheme(savedTheme);
		}
	);
}

function preview<Name, Value>(load: (name: Name) => Promise<Value>, apply: (value: Value) => void, restore: () => void) {
	let active = true;
	let request = 0;
	return {
		async preview(name: Name) {
			const current = ++request;
			try {
				const value = await load(name);
				if (!active || current !== request) return false;
				apply(value);
				return true;
			} catch (error) {
				if (!active || current !== request) return false;
				throw error;
			}
		},
		end() {
			active = false;
			restore();
		}
	};
}

export function iconSettings() {
	return icons;
}

export async function saveIconSetting(change: { rig: string | null } | { automatic: boolean } | { instructions: string }) {
	const response = await fetch('/api/icon-settings', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(change)
	});
	if (!response.ok) throw new Error(await response.text());
	icons = await response.json();
}

export function commitRig(): string | null {
	return committer;
}

export async function saveCommitRig(name: string) {
	const response = await fetch('/api/commit-rig', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(name)
	});
	if (!response.ok) throw new Error(await response.text());
	committer = await response.json();
}

export function commitInstructions(): string {
	return instructions;
}

export async function saveCommitInstructions(text: string) {
	const response = await fetch('/api/commit-instructions', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(text)
	});
	if (!response.ok) throw new Error(await response.text());
	instructions = await response.json();
}

export function modes(agent: Agent): Mode[] {
	return offeredModes[agent] ?? [];
}

export function defaultMode(agent: Agent) {
	return { 'claude-code': 'auto', codex: 'approve-for-me', copilot: 'default', antigravity: 'default', opencode: 'default' }[agent];
}

export function effortChoice(agent: Agent, value: string) {
	if (agent === 'codex' && value === 'persistent') return { value, label: '∞ persistent', detail: 'Long tasks · higher token use' };
	if (agent === 'codex' && value === 'ultra') return { value, label: value, detail: 'Maximum reasoning · delegates to Subagents' };
	return { value, label: value };
}

/** What a Rig starts Chats with, e.g. "opus · high · Default mode". */
export function rigSummary(rig: Rig) {
	const value = rig.mode ?? defaultMode(rig.agent);
	const label = modes(rig.agent).find((choice) => choice.value === value)?.label ?? value;
	return [rig.model ?? 'Default model', rig.effort && effortChoice(rig.agent, rig.effort).label, label && `${label[0].toUpperCase()}${label.slice(1)} mode`, rig.speed !== 'standard' && rig.speed !== 'default' && rig.speed, rig.ultracode === 'on' && 'Ultracode on'].filter(Boolean).join(' · ');
}

export async function saveModes(agent: Agent, values: string[]) {
	const response = await fetch('/api/modes', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify({ agent, modes: values })
	});
	if (!response.ok) throw new Error(await response.text());
	offeredModes = await response.json();
}

export function rigs(): Rig[] {
	return configured;
}

export function runsOn(host: string | undefined, agent: Agent): boolean {
	if (host) return agent === 'claude-code' || agent === 'codex';
	if (hostInfo().edition !== 'work' || agent === 'copilot' || agent === 'opencode') return true;
	return !!toolkit()?.some((entry) => entry.agent === agent && entry.work && ready(entry));
}

export async function saveRig(settings: { original?: string; name: string; agent: Agent; model?: string; effort?: string; speed?: string; ultracode?: string; mode: string; disabled_tools: string[] }) {
	const response = await fetch('/api/rigs', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(settings)
	});
	if (!response.ok) throw new Error(await response.text());
	configured = await response.json();
}

export async function deleteRig(name: string) {
	const response = await fetch('/api/rigs', {
		method: 'DELETE',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(name)
	});
	if (!response.ok) throw new Error(await response.text());
	configured = await response.json();
}

/** Puts named entries in `order` at once, ahead of the save, so a reorder never springs back while it is sent. */
function arranged<T extends { name: string }>(list: T[], order: string[]) {
	return [...order.flatMap((name) => list.filter((entry) => entry.name === name)), ...list.filter((entry) => !order.includes(entry.name))];
}

export async function reorderRigs(order: string[]) {
	const previous = configured;
	const optimistic = (configured = arranged(configured, order));
	try {
		const response = await fetch('/api/rigs/order', {
			method: 'PUT',
			headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify(order)
		});
		if (!response.ok) throw new Error(await response.text());
		configured = await response.json();
	} catch (error) {
		if (configured === optimistic) configured = previous;
		throw error;
	}
}

export function templates(projectId: string): Template[] {
	return supports(projectHost(projectId), 'cloud-hosts') ? offered : offered.filter(({ name }) => name !== 'cloud-setup');
}

export function clips(): Clip[] {
	return kept;
}

export async function saveClip(clip: { original?: string; name: string; text: string }) {
	const response = await fetch('/api/clips', {
		method: 'PUT',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(clip)
	});
	if (!response.ok) throw new Error(await response.text());
	kept = await response.json();
}

export async function deleteClip(name: string) {
	const response = await fetch('/api/clips', {
		method: 'DELETE',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify(name)
	});
	if (!response.ok) throw new Error(await response.text());
	kept = await response.json();
}

export async function reorderClips(order: string[]) {
	const previous = kept;
	const optimistic = (kept = arranged(kept, order));
	try {
		const response = await fetch('/api/clips/order', {
			method: 'PUT',
			headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify(order)
		});
		if (!response.ok) throw new Error(await response.text());
		kept = await response.json();
	} catch (error) {
		if (kept === optimistic) kept = previous;
		throw error;
	}
}

export function leader(): string {
	return chord;
}

export function keybarExtras(): string[] {
	return extras;
}

let cachedAppearance: { key: string; value: Appearance } | undefined;

export function appearance(): Appearance {
	// Reading these re-runs the caller when the config or the color scheme changes.
	const rev = revision;
	const dark = isDark();
	const fontSize = textSize('code');
	const key = `${rev}:${dark}:${fontSize}:${scrollback}`;
	if (cachedAppearance?.key === key) return cachedAppearance.value;
	const style = getComputedStyle(document.documentElement);
	const token = (name: string) => style.getPropertyValue(name).trim();
	const ansi = (n: number) => token(`--ansi-${n}`);
	const value: Appearance = {
		theme: {
			background: token('--color-bg'),
			foreground: token('--color-fg'),
			cursor: token('--color-cursor'),
			selectionBackground: token('--color-selection-bg'),
			selectionForeground: token('--color-selection-fg'),
			black: ansi(0),
			red: ansi(1),
			green: ansi(2),
			yellow: ansi(3),
			blue: ansi(4),
			magenta: ansi(5),
			cyan: ansi(6),
			white: ansi(7),
			brightBlack: ansi(8),
			brightRed: ansi(9),
			brightGreen: ansi(10),
			brightYellow: ansi(11),
			brightBlue: ansi(12),
			brightMagenta: ansi(13),
			brightCyan: ansi(14),
			brightWhite: ansi(15)
		},
		fontFamily: token('--font-mono'),
		fontSize,
		scrollback
	};
	cachedAppearance = { key, value };
	return value;
}
