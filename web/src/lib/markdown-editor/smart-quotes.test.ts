import { history, undo } from '@codemirror/commands';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { yamlFrontmatter } from '@codemirror/lang-yaml';
import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { describe, expect, it } from 'vitest';
import { footnotes } from './live-preview.ts';
import { curlyQuote, smartQuotes } from './smart-quotes.ts';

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
		['line one\n|', '“'],
		['(|', '“'],
		['[|', '“'],
		['{|', '“'],
		['word—|', '“'],
		['word–|', '“'],
		['- |', '“'],
		['# |', '“'],
		['> |', '“'],
		['>|', '“'],
		['**|', '“'],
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
		['word!|', '”'],
		['“|', '”'],
		['“word‘inner’|', '”'],
		['*word*|', '”'],
		['_word_|', '”'],
		['**word**|', '”'],
		['~~word~~|', '”'],
		['use `code`|', '”'],
		['see [a](http://x)|', '”'],
		['see https://example.com|', '”'],
		['see https://example.com/page|', '”'],
		['see <http://example.com>|', '”'],
		['a <b>word</b>|', '”']
	])('closes a double quote in %j', (marked, expected) => {
		expect(typedAt(marked)).toBe(expected);
	});

	it.each([
		['don|', '’'],
		['the dogs|', '’'],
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

describe('smartQuotes', () => {
	function editor(doc: string, cursor: number) {
		return new EditorView({
			state: EditorState.create({
				doc,
				selection: { anchor: cursor },
				extensions: [history(), language, smartQuotes]
			})
		});
	}

	function type(view: EditorView, text: '"' | "'") {
		const { from, to } = view.state.selection.main;
		const insert = () =>
			view.state.update({
				changes: { from, to, insert: text },
				selection: { anchor: from + text.length },
				userEvent: 'input.type'
			});
		return view.state.facet(EditorView.inputHandler).some((handler) => handler(view, from, to, text, insert));
	}

	it('replaces the selection and leaves the cursor after the quote', () => {
		const view = editor('a word', 2);
		view.dispatch({ selection: { anchor: 2, head: 6 } });
		expect(type(view, '"')).toBe(true);
		expect(view.state.doc.toString()).toBe('a “');
		expect(view.state.selection.main.head).toBe(3);
		view.destroy();
	});

	it('undoes to the straight quote', () => {
		const view = editor('word', 4);
		type(view, '"');
		expect(view.state.doc.toString()).toBe('word”');
		undo(view);
		expect(view.state.doc.toString()).toBe('word"');
		expect(view.state.selection.main.head).toBe(5);
		view.destroy();
	});
});
