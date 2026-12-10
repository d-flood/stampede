import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { EditorState } from '@codemirror/state';
import { EditorView, type Command } from '@codemirror/view';
import { describe, expect, it } from 'vitest';
import {
	cycleHeading,
	insertLink,
	toggleBold,
	toggleBullets,
	toggleCode,
	toggleItalic,
	toggleNumbers,
	toggleQuote,
	toggleTasks
} from './markup.ts';

// `«` and `»` mark a selection; `▮` marks a caret.
function run(command: Command, marked: string) {
	const caret = marked.indexOf('▮');
	const doc = marked.replace(/[«»▮]/g, '');
	const selection = caret >= 0 ? { anchor: caret } : { anchor: marked.indexOf('«'), head: marked.indexOf('»') - 1 };
	const view = new EditorView({
		state: EditorState.create({ doc, selection, extensions: [markdown({ base: markdownLanguage })] })
	});
	command(view);
	const text = view.state.doc.toString();
	const { from, to } = view.state.selection.main;
	view.destroy();
	return from === to ? text.slice(0, from) + '▮' + text.slice(from) : `${text.slice(0, from)}«${text.slice(from, to)}»${text.slice(to)}`;
}

describe('inline marks', () => {
	it.each([
		[toggleBold, 'a «word» here', 'a **«word»** here'],
		[toggleBold, 'a **«word»** here', 'a «word» here'],
		[toggleBold, 'a «word »here', 'a **«word»** here'],
		[toggleBold, 'a ▮', 'a **▮**'],
		[toggleBold, 'a **▮**', 'a ▮'],
		[toggleItalic, 'a «word»', 'a *«word»*'],
		[toggleItalic, 'a *«word»*', 'a «word»'],
		[toggleItalic, 'a **«word»**', 'a ***«word»***'],
		[toggleItalic, 'a ***«word»***', 'a **«word»**'],
		[toggleBold, 'a ***«word»***', 'a *«word»*'],
		[toggleCode, 'run «ls»', 'run `«ls»`'],
		[toggleCode, 'run `«ls»`', 'run «ls»']
	])('%o turns %j into %j', (command, before, after) => {
		expect(run(command, before)).toBe(after);
	});
});

describe('line marks', () => {
	it.each([
		[cycleHeading, 'Title▮', '# Title▮'],
		[cycleHeading, '# Title▮', '## Title▮'],
		[cycleHeading, '### Title▮', 'Title▮'],
		[cycleHeading, '> Quoted▮', '> # Quoted▮'],
		[cycleHeading, '- item▮', '- # item▮'],
		[toggleBullets, '▮', '- ▮'],
		[toggleBullets, '«one\ntwo»', '- «one\n- two»'],
		[toggleBullets, '- «one\n- two»', '«one\ntwo»'],
		[toggleBullets, '«one\n\ntwo»', '- «one\n\n- two»'],
		[toggleBullets, '«one\n»two', '- «one\n»two'],
		[toggleNumbers, '«one\ntwo»', '1. «one\n2. two»'],
		[toggleNumbers, '- «one\n- two»', '1. «one\n2. two»'],
		[toggleTasks, '- item▮', '- [ ] item▮'],
		[toggleBullets, '- [x] item▮', '- item▮'],
		[toggleBullets, '> quoted▮', '> - quoted▮'],
		[toggleQuote, '«one\n\ntwo»', '> «one\n>\n> two»'],
		[toggleQuote, '> «one\n>\n> two»', '«one\n\ntwo»'],
		[toggleQuote, '▮', '> ▮']
	])('%o turns %j into %j', (command, before, after) => {
		expect(run(command, before)).toBe(after);
	});
});

describe('insertLink', () => {
	it.each([
		['see ▮', 'see [▮]()'],
		['see «Stego»', 'see [Stego](▮)'],
		['see «https://example.com»', 'see [▮](https://example.com)']
	])('turns %j into %j', (before, after) => {
		expect(run(insertLink, before)).toBe(after);
	});
});
