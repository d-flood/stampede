import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { yamlFrontmatter } from '@codemirror/lang-yaml';
import { EditorState } from '@codemirror/state';
import { describe, expect, it } from 'vitest';
import { footnotes } from './live-preview.ts';
import { curlyQuote } from './smart-quotes.ts';

const language = yamlFrontmatter({
	content: markdown({ base: markdownLanguage, extensions: [footnotes] })
});

function typedAt(marked: string, quote: '"' | "'" = '"') {
	const pos = marked.indexOf('|');
	const doc = marked.slice(0, pos) + quote + marked.slice(pos + 1);
	return curlyQuote(EditorState.create({ doc, extensions: [language] }), pos, quote);
}

describe('curlyQuote', () => {
	it.each([
		['|', '“'],
		['she said |', '“'],
		['(|', '“'],
		['[|', '“'],
		['{|', '“'],
		['word—|', '“'],
		['word–|', '“'],
		['>|', '“'],
		['*|', '“'],
		['_|', '“'],
		['~~|', '“'],
		['**|bold**', '“'],
		['‘|', '“'],
		['[^1]: She said |', '“'],
		['---\ntitle: x\n---\n|', '“'],
		['```\nx\n```\n|', '“'],
		['    code\n\n|', '“'],
		['<div>a</div>\n\n|', '“']
	])('opens a double quote in %j', (marked, expected) => {
		expect(typedAt(marked)).toBe(expected);
	});

	it.each([
		['word|', '”'],
		['word.|', '”'],
		['“|', '”'],
		['“word‘inner’|', '”'],
		['*word*|', '”'],
		['_word_|', '”'],
		['**word**|', '”'],
		['~~word~~|', '”'],
		['use `code`|', '”'],
		['see [a](http://x)|', '”'],
		['see https://example.com/page|', '”'],
		['see <http://example.com>|', '”'],
		['a <b>word</b>|', '”']
	])('closes a double quote in %j', (marked, expected) => {
		expect(typedAt(marked)).toBe(expected);
	});

	it.each([
		['don|', '’'],
		['‘|', '’'],
		['she said |', '‘'],
		['“|', '‘'],
		['|', '‘']
	])('picks a single quote in %j', (marked, expected) => {
		expect(typedAt(marked, "'")).toBe(expected);
	});

	it.each([
		['closed code span', 'a `say | it` b'],
		['closed double-backtick span', 'a ``say | it`` b'],
		['code span being typed', 'a `say |'],
		['double-backtick span being typed', 'a ``one ` two |'],
		['closed fence', '```js\nconst a = |;\n```'],
		['fence being typed', '```js\nconst a = |'],
		['indented code', 'para\n\n    x = |'],
		['frontmatter', '---\ntitle: |\n---\nbody'],
		['frontmatter being typed', '---\ntitle: |'],
		['closed link title', '[a](http://x |t") b'],
		['link title being typed', '[a](http://x |'],
		['link title being closed', '[a](http://x "title|'],
		['image title being typed', '![a](pic.png |'],
		['reference title being typed', '[a]: http://x |'],
		['closed html attribute', '<a href=|x">y</a>'],
		['html attribute being typed', 'see <a href=|'],
		['html block', '<div class=|'],
		['inside a bare url', 'https://example.com/a|b'],
		['escaped', 'a \\|']
	])('stays straight in %s', (_name, marked) => {
		expect(typedAt(marked)).toBeNull();
	});

	it('curls again after a code span is closed earlier on the line', () => {
		expect(typedAt('`a` and |')).toBe('“');
		expect(typedAt('``a`b`` and |')).toBe('“');
	});

	it('ignores an escaped backtick', () => {
		expect(typedAt('a \\` and |')).toBe('“');
	});
});
