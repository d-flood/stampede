import { history, undo } from '@codemirror/commands';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { EditorState } from '@codemirror/state';
import { EditorView, runScopeHandlers } from '@codemirror/view';
import { afterEach, describe, expect, it } from 'vitest';
import { addColumn, displayWidth, tableHelper } from './tables.ts';

const CARET = '▮';
const views: EditorView[] = [];

afterEach(() => {
	for (const view of views.splice(0)) view.destroy();
});

function editor(marked: string) {
	const view = new EditorView({
		state: EditorState.create({
			doc: marked.replace(CARET, ''),
			selection: { anchor: marked.indexOf(CARET) },
			extensions: [history(), markdown({ base: markdownLanguage }), tableHelper]
		})
	});
	views.push(view);
	return view;
}

function shown(view: EditorView) {
	const doc = view.state.doc.toString();
	const { head } = view.state.selection.main;
	return doc.slice(0, head) + CARET + doc.slice(head);
}

function press(view: EditorView, key: string, shiftKey = false) {
	return runScopeHandlers(view, new KeyboardEvent('keydown', { key, shiftKey }), 'editor');
}

function type(view: EditorView, text: string) {
	const { from, to } = view.state.selection.main;
	view.dispatch({ changes: { from, to, insert: text }, selection: { anchor: from + text.length }, userEvent: 'input.type' });
}

describe('making a table', () => {
	it('turns a header row into a padded table on Enter', () => {
		const view = editor(`| Witness | Date${CARET}`);
		press(view, 'Enter');
		expect(shown(view)).toBe(`| Witness | Date |\n| ------- | ---- |\n| ${CARET}        |      |`);
	});

	it('undoes to a plain line break', () => {
		const view = editor(`| Witness | Date |${CARET}`);
		press(view, 'Enter');
		undo(view);
		expect(shown(view)).toBe(`| Witness | Date |\n${CARET}`);
	});

	it('keeps a blockquote around the new rows', () => {
		const view = editor(`> | a | b${CARET}`);
		press(view, 'Enter');
		expect(shown(view)).toBe(`> | a   | b   |\n> | --- | --- |\n> | ${CARET}    |     |`);
	});

	it.each([
		['prose with a pipe', `a | b${CARET}`],
		['a single pipe', `| a${CARET}`],
		['the caret mid-line', `| a ${CARET}| b |`],
		['a code block', `\`\`\`\n| a | b |${CARET}\n\`\`\``]
	])('leaves Enter alone after %s', (_name, marked) => {
		const view = editor(marked);
		expect(press(view, 'Enter')).toBe(false);
	});
});

describe('inside a table', () => {
	const table = '| Witness | Date |\n| ------- | ---- |\n';

	it('adds a row below on Enter and re-pads', () => {
		const view = editor(`${table}| Codex Sinaiticus${CARET} | c. 350 |`);
		press(view, 'Enter');
		expect(shown(view)).toBe(
			'| Witness          | Date   |\n| ---------------- | ------ |\n| Codex Sinaiticus | c. 350 |\n' +
				`| ${CARET}                 |        |`
		);
	});

	it('adds the first body row when Enter is pressed in the header', () => {
		const view = editor(`| a${CARET} | b |\n| --- | --- |\n| 1   | 2   |`);
		press(view, 'Enter');
		expect(shown(view)).toBe(`| a   | b   |\n| --- | --- |\n| ${CARET}    |     |\n| 1   | 2   |`);
	});

	it('ends the table on Enter in an empty last row', () => {
		const view = editor(`| a | b |\n|---|---|\n| 1 | 2 |\n|  | ${CARET} |`);
		press(view, 'Enter');
		expect(shown(view)).toBe(`| a   | b   |\n| --- | --- |\n| 1   | 2   |\n\n${CARET}`);
	});

	it('adds a row rather than ending a table with no rows yet', () => {
		const view = editor(`| a | b${CARET}`);
		press(view, 'Enter');
		press(view, 'Enter');
		expect(shown(view)).toBe(`| a   | b   |\n| --- | --- |\n|     |     |\n| ${CARET}    |     |`);
	});

	it('makes room above the table on Enter at its very start', () => {
		const view = editor(`${CARET}${table}| 1 | 2 |`);
		expect(press(view, 'Enter')).toBe(false);
	});

	it('moves between cells with Tab and Shift-Tab', () => {
		const view = editor(`${table}| a${CARET} | b |`);
		press(view, 'Tab');
		expect(shown(view)).toBe(`| Witness | Date |\n| ------- | ---- |\n| a       | b${CARET}    |`);
		press(view, 'Tab', true);
		expect(shown(view)).toBe(`| Witness | Date |\n| ------- | ---- |\n| a${CARET}       | b    |`);
		press(view, 'Tab', true);
		expect(shown(view)).toBe(`| Witness | Date${CARET} |\n| ------- | ---- |\n| a       | b    |`);
	});

	it('adds a row when Tab leaves the last cell', () => {
		const view = editor(`${table}| a | b${CARET} |`);
		press(view, 'Tab');
		expect(shown(view)).toBe(`${table}| a       | b    |\n| ${CARET}        |      |`);
	});

	it('adds a column after the caret', () => {
		const view = editor(`| a${CARET} | b |\n| --- | --- |`);
		addColumn(view);
		expect(shown(view)).toBe(`| a   | ${CARET}    | b   |\n| --- | --- | --- |`);
	});

	it('keeps column alignment', () => {
		const view = editor(`| left | mid | right${CARET} |\n|:-|:-:|-:|\n| a | b | c |`);
		press(view, 'Tab');
		expect(view.state.doc.toString()).toBe(
			'| left | mid | right |\n| :--- | :-: | ----: |\n| a    |  b  |     c |'
		);
	});

	it('picks up cells typed past the header', () => {
		const view = editor(`| a | b |\n|---|---|\n| 1 | 2 | 3${CARET}`);
		press(view, 'Tab');
		expect(view.state.doc.toString()).toBe('| a   | b   |     |\n| --- | --- | --- |\n| 1   | 2   | 3   |\n|     |     |     |');
	});
});

describe('leaving a table', () => {
	it('pads a table that was typed in', () => {
		const view = editor(`| a | b |\n|---|---|\n| 1 | ${CARET} |\n\nafter`);
		type(view, 'wide cell');
		view.dispatch({ selection: { anchor: view.state.doc.length } });
		expect(shown(view)).toBe(`| a   | b         |\n| --- | --------- |\n| 1   | wide cell |\n\nafter${CARET}`);
	});

	it('leaves a table that was only visited alone', () => {
		const text = '| a | b |\n|---|---|\n| 1 | 2 |\n\nafter';
		const view = editor(`| a${CARET} | b |\n|---|---|\n| 1 | 2 |\n\nafter`);
		view.dispatch({ selection: { anchor: text.length } });
		expect(view.state.doc.toString()).toBe(text);
	});

	it('undoes the padding with the selection back in the table', () => {
		const view = editor(`| a | b |\n|---|---|\n| 1 | 2${CARET} |\n\nafter`);
		type(view, '2');
		view.dispatch({ selection: { anchor: view.state.doc.length } });
		undo(view);
		expect(shown(view)).toBe(`| a | b |\n|---|---|\n| 1 | 22${CARET} |\n\nafter`);
	});
});

describe('displayWidth', () => {
	it.each([
		['plain', 'abc', 3],
		['combining accents', 'ἒν', 2],
		['CJK', '漢字', 4],
		['emoji', '📜', 2],
		['emoji with a joiner', '👩‍💻', 2]
	])('counts %s', (_name, text, width) => {
		expect(displayWidth(text)).toBe(width);
	});
});
