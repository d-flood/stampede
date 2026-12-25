import type { HostPath } from '#lib/paths.ts';
import { codeLines, fenceParser } from '#lib/chat/highlight.ts';
import { registerMarkdownClearer } from '#lib/chat/markdown-cache.ts';
import { highlight } from '#lib/editor/theme.ts';
import { fileIcon } from '#lib/editor/file-icon.ts';
import { fileLink, sourceLink } from '#lib/links.ts';
import MarkdownIt from 'markdown-it';
import footnote from 'markdown-it-footnote';
import { StyleModule } from 'style-mod';
import Check from '~icons/ph/check?raw';
import Copy from '~icons/ph/copy?raw';

const footnotes = ['footnote_def', 'footnote_ref'];
const markdown = new MarkdownIt({ breaks: true, linkify: true, highlight: highlighted }).use(footnote).disable([...footnotes, 'footnote_inline']);
const validate = markdown.validateLink;
let renderingHost: HostPath = { os: 'linux', home: '' };
markdown.validateLink = (url) => (/^file:/i.test(url) ? !!fileLink(url, renderingHost) : validate(url));
const rules = markdown.renderer.rules;
const copy = `<button class="copy" type="button" aria-label="Copy">${Copy}${Check}</button>`;
const maxCacheBytes = 512 << 10;
const maxEntryBytes = 96 << 10;
let loading = false;
const caches: (() => void)[] = [];

if (highlight.module) StyleModule.mount(document, highlight.module);

function highlighted(code: string, info: string): string {
	const syntax = fenceParser(info);
	if (syntax === 'loading') loading = true;
	if (!syntax || syntax === 'loading') return '';
	const escape = markdown.utils.escapeHtml;
	return codeLines(code, syntax)
		.map((line) => line.map(({ text, classes }) => (classes ? `<span class="${classes}">${escape(text)}</span>` : escape(text))).join(''))
		.join('\n');
}

const image = rules.image!;
rules.image = (tokens, index, options, env, self) => {
	if (!env?.unattended) return image(tokens, index, options, env, self);
	const { escapeHtml } = markdown.utils;
	const source = String(tokens[index].attrGet('src'));
	return `<a href="${escapeHtml(source)}" target="_blank" rel="noreferrer">${escapeHtml(tokens[index].content || source)}</a>`;
};

rules.link_open = (tokens, index, options, env, self) => {
	const token = tokens[index];
	token.attrSet('target', '_blank');
	token.attrSet('rel', 'noreferrer');
	const href = token.attrGet('href');
	const file = env?.files && typeof href === 'string' && !sourceLink(href) ? fileLink(href, renderingHost) : undefined;
	if (!file) return self.renderToken(tokens, index, options);
	token.attrJoin('class', 'file');
	return `${self.renderToken(tokens, index, options)}<span>${fileIcon(file.path)}</span>`;
};

for (const name of ['fence', 'code_block'] as const) {
	const rule = rules[name]!;
	rules[name] = (tokens, index, options, env, self) => {
		const html = rule(tokens, index, options, env, self);
		return env?.copy ? `<div class="code-block">${html}${copy}</div>` : html;
	};
}

rules.footnote_caption = (tokens, index) => String((tokens[index].meta as { id: number }).id + 1);

rules.table_open = (tokens, index, options, env, self) => (env?.copy ? '<div class="table">' : '') + self.renderToken(tokens, index, options);
rules.table_close = (tokens, index, options, env, self) => self.renderToken(tokens, index, options) + (env?.copy ? '</div>' : '');

const inline = rules.code_inline!;
rules.code_inline = (tokens, index, options, env, self) => {
	const html = inline(tokens, index, options, env, self);
	return env?.copy && tokens[index].content.length >= 20 ? `<span class="code-inline">${html}${copy}</span>` : html;
};

// CSS can't size a column by its text length, and without a floor long text shrinks to its longest word.
markdown.core.ruler.push('column_widths', ({ tokens }) => {
	const longest: number[] = [];
	let table = 0;
	let column = 0;
	tokens.forEach((token, index) => {
		if (token.type === 'table_open') {
			table = index;
			longest.length = 0;
		}
		if (token.type === 'tr_open') column = 0;
		if (token.type === 'th_open' || token.type === 'td_open') {
			const length = tokens[index + 1].children!.reduce((sum, child) => sum + child.content.length, 0);
			longest[column] = Math.max(longest[column] ?? 0, length);
			column++;
		}
		if (token.type === 'table_close') {
			tokens.slice(table, index).filter(({ type }) => type === 'th_open').forEach((header, position) => {
				const width = Math.round(Math.min(longest[position] / 5, 30));
				header.attrSet('style', `${header.attrGet('style') ?? ''};min-width:${width}ch`);
			});
		}
	});
});

function cached(render: (text: string) => string) {
	const rendered = new Map<string, string>();
	let bytes = 0;
	caches.push(() => {
		rendered.clear();
		bytes = 0;
	});
	return (text: string, cache = true) => {
		if (!cache) return render(text);
		const existing = rendered.get(text);
		if (existing !== undefined) {
			rendered.delete(text);
			rendered.set(text, existing);
			return existing;
		}
		loading = false;
		const html = render(text);
		const size = 2 * (text.length + html.length);
		if (loading || size > maxEntryBytes) return html;
		rendered.set(text, html);
		bytes += size;
		while (rendered.size > 200 || bytes > maxCacheBytes) {
			const [key, value] = rendered.entries().next().value!;
			bytes -= 2 * (key.length + value.length);
			rendered.delete(key);
		}
		return html;
	};
}

let streamCache: { os: HostPath['os']; prefix: string; html: string } | undefined;

export function clearMarkdownCache() {
	for (const clear of caches) clear();
	streamCache = undefined;
}

registerMarkdownClearer(clearMarkdownCache);

/** Finds a safe paragraph break outside fenced code blocks so long streaming replies only re-render their tail. */
function streamingSplit(text: string, startAt = 0): number {
	const cut = text.lastIndexOf('\n\n');
	if (cut < 64 || cut < startAt) return -1;
	let fence: string | undefined;
	let at = startAt;
	while (at < cut) {
		const nl = text.indexOf('\n', at);
		const end = nl < 0 || nl > cut ? cut : nl;
		const line = text.slice(at, end).trimStart();
		const match = line.match(/^(`{3,}|~{3,})/);
		if (match) {
			if (!fence) fence = match[1];
			else if (line.startsWith(fence) && line.slice(fence.length).trim() === '') fence = undefined;
		}
		if (nl < 0 || nl >= cut) break;
		at = nl + 1;
	}
	if (fence) return -1;
	// Reference-style links/definitions can refer to targets later in the message; stay conservative if any exist.
	if (/\n\[[^\]]+\]:/.test(text.slice(cut))) return -1;
	return cut + 2;
}

export const renderDocument = cached((text) => {
	markdown.enable(footnotes);
	try {
		return markdown.render(text);
	} finally {
		markdown.disable(footnotes);
	}
});
/** Links to images instead of loading them, as showing one tells its server whatever the address says. */
export const renderUnattended = cached((text) => markdown.render(text, { copy: true, unattended: true }));
const copyable = Object.fromEntries((['linux', 'macos', 'windows'] as const).map((os) => [os, cached((text) => {
	const host: HostPath = { os, home: '' };
	const previous = renderingHost;
	renderingHost = host;
	try {
		return markdown.render(text, { copy: true, files: true });
	} finally {
		renderingHost = previous;
	}
})]));

const PLAIN_TAIL_SYNTAX = /[*_`~[\]<>\\#&|:\n\r]|www\.|^\s*(?:[-+•>]|\d+[.)])\s|^[-=_]{3}/i;

function splitTail(tail: string, os: HostPath['os']): { tail: string; plainTail: string } {
	if (tail.length > 0 && !PLAIN_TAIL_SYNTAX.test(tail)) return { tail: '', plainTail: tail };
	return { tail: copyable[os](tail, false), plainTail: '' };
}

/** Splits a streaming reply into a stable cached prefix HTML and a small live tail so DOM updates only touch the tail. */
export function renderStreaming(text: string, host: HostPath): { prefix: string; tail: string; plainTail: string } {
	const reused = streamCache?.os === host.os && text.startsWith(streamCache.prefix) ? streamCache : undefined;
	const split = streamingSplit(text, reused ? reused.prefix.length : 0);
	if (split > 0) {
		const prefix = text.slice(0, split);
		const tail = text.slice(split);
		if (reused && reused.prefix.length === split) {
			return { prefix: reused.html, ...splitTail(tail, host.os) };
		}
		loading = false;
		const html = reused
			? reused.html + copyable[host.os](text.slice(reused.prefix.length, split), false)
			: copyable[host.os](prefix, false);
		streamCache = loading ? undefined : { os: host.os, prefix, html };
		return { prefix: html, ...splitTail(tail, host.os) };
	}
	if (reused) {
		return { prefix: reused.html, ...splitTail(text.slice(reused.prefix.length), host.os) };
	}
	streamCache = undefined;
	return { prefix: '', ...splitTail(text, host.os) };
}

export function renderCopyable(text: string, cache: boolean, host: HostPath) {
	if (!cache) {
		const { prefix, tail, plainTail } = renderStreaming(text, host);
		return prefix + (plainTail ? `<p>${markdown.utils.escapeHtml(plainTail)}</p>` : tail);
	}
	return copyable[host.os](text, cache);
}
