import { EditorSelection, type EditorState } from '@codemirror/state';
import type { Command } from '@codemirror/view';

type LineEdit = { from: number; to: number; insert: string } | null;

const LEAD = /^(?:\s*> ?)*\s*/;
const HEADING = /^#{1,6} +/;
const LIST = /^(?:[-*+] \[[ xX]\] |[-*+] |\d+[.)] )/;
const LISTS = {
	bullet: { pattern: /^[-*+] (?!\[[ xX]\] )/, marker: () => '- ' },
	numbered: { pattern: /^\d+[.)] /, marker: (index: number) => `${index + 1}. ` },
	task: { pattern: /^[-*+] \[[ xX]\] /, marker: () => '- [ ] ' }
};
const URL = /^https?:\/\/\S+$/;

function runLength(text: string, char: string, fromEnd: boolean) {
	let count = 0;
	while (count < text.length && text[fromEnd ? text.length - 1 - count : count] === char) count++;
	return count;
}

// `*` and `**` share a character, so only an odd run of asterisks holds an italic.
function wrapped(before: number, after: number, size: number) {
	if (before < size || after < size) return false;
	return size > 1 || (before % 2 === 1 && after % 2 === 1);
}

function toggleWrap(mark: string): Command {
	return (view) => {
		const { state } = view;
		view.dispatch(
			state.changeByRange((range) => {
				const text = state.sliceDoc(range.from, range.to);
				// Emphasis can't open or close against a space, which a double-tap often selects.
				const from = range.from + text.length - text.trimStart().length;
				const to = Math.max(from, range.to - (text.length - text.trimEnd().length));
				const before = runLength(state.sliceDoc(state.doc.lineAt(from).from, from), mark[0], true);
				const after = runLength(state.sliceDoc(to, state.doc.lineAt(to).to), mark[0], false);
				if (wrapped(before, after, mark.length)) {
					return {
						changes: [
							{ from: from - mark.length, to: from },
							{ from: to, to: to + mark.length }
						],
						range: EditorSelection.range(from - mark.length, to - mark.length)
					};
				}
				return {
					changes: [
						{ from, insert: mark },
						{ from: to, insert: mark }
					],
					range: EditorSelection.range(from + mark.length, to + mark.length)
				};
			}),
			{ scrollIntoView: true, userEvent: 'input.format' }
		);
		return true;
	};
}

export const toggleBold = toggleWrap('**');
export const toggleItalic = toggleWrap('*');
export const toggleCode = toggleWrap('`');

function selectedLines(state: EditorState) {
	const { from, to, empty } = state.selection.main;
	const end = state.doc.lineAt(to);
	const last = !empty && to === end.from ? end.number - 1 : end.number;
	const lines = [];
	for (let number = state.doc.lineAt(from).number; number <= last; number++) lines.push(state.doc.line(number));
	return lines;
}

function editLines(edit: (texts: string[]) => LineEdit[]): Command {
	return (view) => {
		const { state } = view;
		const lines = selectedLines(state);
		const edits = edit(lines.map((line) => line.text));
		const changes = state.changes(
			edits.flatMap((each, index) =>
				each ? [{ from: lines[index].from + each.from, to: lines[index].from + each.to, insert: each.insert }] : []
			)
		);
		view.dispatch({
			changes,
			selection: state.selection.map(changes, 1),
			scrollIntoView: true,
			userEvent: 'input.format'
		});
		return true;
	};
}

function split(text: string) {
	const lead = LEAD.exec(text)![0];
	return { lead: lead.length, rest: text.slice(lead.length) };
}

function splitItem(text: string) {
	const { lead, rest } = split(text);
	const marker = LIST.exec(rest)?.[0].length ?? 0;
	return { lead: lead + marker, rest: rest.slice(marker) };
}

export const cycleHeading = editLines((texts) => {
	const level = HEADING.exec(splitItem(texts[0]).rest)?.[0].trim().length ?? 0;
	const insert = level >= 3 ? '' : `${'#'.repeat(level + 1)} `;
	return texts.map((text) => {
		const { lead, rest } = splitItem(text);
		if (!rest.trim() && texts.length > 1) return null;
		return { from: lead, to: lead + (HEADING.exec(rest)?.[0].length ?? 0), insert };
	});
});

function toggleList(kind: keyof typeof LISTS): Command {
	const { pattern, marker } = LISTS[kind];
	return editLines((texts) => {
		const lines = texts.map(split).filter(({ rest }) => texts.length === 1 || rest.trim());
		const removing = lines.length > 0 && lines.every(({ rest }) => pattern.test(rest));
		let index = 0;
		return texts.map((text) => {
			const { lead, rest } = split(text);
			if (!rest.trim() && texts.length > 1) return null;
			const insert = removing ? '' : marker(index++);
			return { from: lead, to: lead + (LIST.exec(rest)?.[0].length ?? 0), insert };
		});
	});
}

export const toggleBullets = toggleList('bullet');
export const toggleNumbers = toggleList('numbered');
export const toggleTasks = toggleList('task');

export const toggleQuote = editLines((texts) => {
	const quoted = (text: string) => /^\s*>/.test(text);
	const removing = texts.some(quoted) && texts.every((text) => quoted(text) || !text.trim());
	return texts.map((text) => {
		if (!removing) return { from: 0, to: 0, insert: text.trim() || texts.length === 1 ? '> ' : '>' };
		const mark = /^(\s*)> ?/.exec(text);
		return mark && { from: mark[1].length, to: mark[0].length, insert: '' };
	});
});

export const insertLink: Command = (view) => {
	const { state } = view;
	view.dispatch(
		state.changeByRange((range) => {
			const text = state.sliceDoc(range.from, range.to);
			const insert = URL.test(text) ? `[](${text})` : `[${text}]()`;
			const caret = range.empty || URL.test(text) ? range.from + 1 : range.from + insert.length - 1;
			return { changes: { from: range.from, to: range.to, insert }, range: EditorSelection.cursor(caret) };
		}),
		{ scrollIntoView: true, userEvent: 'input.format' }
	);
	return true;
};

export const insertPipe: Command = (view) => {
	view.dispatch(view.state.replaceSelection('|'), { scrollIntoView: true, userEvent: 'input.type' });
	return true;
};
