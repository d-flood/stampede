import { fenceLanguage, languageOf, syntax } from '#lib/editor/languages.ts';
import { highlight } from '#lib/editor/theme.ts';
import { language, type Language } from '@codemirror/language';
import { EditorState } from '@codemirror/state';
import { highlightCode } from '@lezer/highlight';
import { SvelteMap } from 'svelte/reactivity';

type Parser = Language['parser'];
type Token = { text: string; classes: string };
type Line = { kind: string; prefix: string; tokens: Token[] };

const parsers = new Map<string | undefined, Promise<Parser | undefined>>();
const ready = new Map<string | undefined, Parser | undefined>();
const loaded = new SvelteMap<string | undefined, Parser | undefined>();

function load(name: string | undefined): Promise<Parser | undefined> {
	let found = parsers.get(name);
	if (!found) {
		found = syntax(name).then((extensions) => EditorState.create({ extensions }).facet(language)?.parser);
		found.then(
			(parser) => {
				ready.set(name, parser);
				loaded.set(name, parser);
			},
			() => {
				ready.set(name, undefined);
				loaded.set(name, undefined);
			}
		);
		parsers.set(name, found);
	}
	return found;
}

export function parser(path: string): Promise<Parser | undefined> {
	return load(languageOf(path));
}

export function fenceParser(info: string): Parser | undefined | 'loading' {
	const name = fenceLanguage(info);
	if (!name) return undefined;
	if (ready.has(name)) return ready.get(name);
	load(name);
	return loaded.has(name) ? loaded.get(name) : 'loading';
}

const inline = /\bpython[\d.]*\b[^\n'"|;&]*?(?:-c\s+(?:'([^']*)|"((?:[^"\\]|\\.)*))|<<-?\s*(['"]?)(\w+)\3[^\n]*\n)/dg;

function scripts(code: string): [number, number][] {
	const found: [number, number][] = [];
	const pattern = new RegExp(inline);
	for (let match; (match = pattern.exec(code)); ) {
		let [start, end] = match.indices![1] ?? match.indices![2] ?? [match.index + match[0].length, -1];
		if (end < 0) {
			const terminator = code.slice(start).search(new RegExp(`^\\s*${match[4]}\\s*$`, 'm'));
			end = terminator < 0 ? code.length : start + terminator;
		}
		found.push([start, end]);
		pattern.lastIndex = end;
	}
	return found;
}

function paint(classes: string[], code: string, parser: Parser, offset = 0) {
	let at = offset;
	highlightCode(code, parser.parse(code), highlight,
		(text, style) => {
			classes.fill(style, at, at + text.length);
			at += text.length;
		},
		() => at++);
}

export function codeLines(code: string, parser?: Parser, python?: Parser): Token[][] {
	if (!parser) return code.split('\n').map((text) => [{ text, classes: '' }]);
	const inlineScripts = python ? scripts(code) : [];
	if (!inlineScripts.length) {
		const lines: Token[][] = [[]];
		highlightCode(
			code,
			parser.parse(code),
			highlight,
			(text, classes) => {
				const line = lines[lines.length - 1];
				const last = line[line.length - 1];
				if (last?.classes === classes) last.text += text;
				else line.push({ text, classes });
			},
			() => lines.push([])
		);
		return lines;
	}
	const classes = new Array<string>(code.length).fill('');
	paint(classes, code, parser);
	for (const [start, end] of inlineScripts) paint(classes, code.slice(start, end), python!, start);
	const lines: Token[][] = [[]];
	let start = 0;
	for (let at = 0; at <= code.length; at++) {
		const nl = at < code.length && code[at] === '\n';
		if (at === code.length || nl || (at > start && classes[at] !== classes[start])) {
			if (at > start) lines[lines.length - 1].push({ text: code.slice(start, at), classes: classes[start] });
			if (nl) lines.push([]);
			start = nl ? at + 1 : at;
		}
	}
	return lines;
}

export function diffLines(diff: string, parser?: Parser): Line[] {
	if (!diff) return [];
	const lines: Line[] = [];
	let chunk: string[] = [];
	let hunk = false;

	function flush() {
		if (!chunk.length) return;
		const before = codeLines(chunk.filter((line) => line[0] !== '+').map((line) => line.slice(1)).join('\n'), parser);
		const after = codeLines(chunk.filter((line) => line[0] !== '-').map((line) => line.slice(1)).join('\n'), parser);
		let a = 0;
		let b = 0;
		for (const line of chunk) {
			const prefix = line[0];
			const tokens = prefix === '-' ? before[a] : after[b];
			if (prefix !== '+') a++;
			if (prefix !== '-') b++;
			lines.push({ kind: prefix === '+' ? 'added' : prefix === '-' ? 'removed' : '', prefix, tokens });
		}
		chunk = [];
	}

	for (const line of diff.replace(/\n$/, '').split('\n')) {
		if (!/^[ +\-]/.test(line) || (!hunk && /^(---|\+\+\+) /.test(line))) {
			flush();
			if (line.startsWith('@@')) hunk = true;
			lines.push({ kind: 'hunk', prefix: '', tokens: [{ text: line, classes: '' }] });
		} else chunk.push(line);
	}
	flush();
	return lines;
}
