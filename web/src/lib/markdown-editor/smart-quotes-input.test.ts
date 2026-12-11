import { history, undo } from '@codemirror/commands';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { yamlFrontmatter } from '@codemirror/lang-yaml';
import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { describe, expect, it } from 'vitest';
import { footnotes } from './live-preview.ts';
import { smartQuotes } from './smart-quotes.ts';

const language = yamlFrontmatter({
	content: markdown({ base: markdownLanguage, extensions: [footnotes] })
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
