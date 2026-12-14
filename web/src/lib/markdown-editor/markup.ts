import { syntaxTree } from '@codemirror/language';
import { EditorSelection, EditorState, findClusterBreak, Prec, StateEffect, StateField, type TransactionSpec } from '@codemirror/state';
import { keymap, type Command } from '@codemirror/view';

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

const format = StateEffect.define<string>();
const pending = StateField.define<string>({
	create: () => '',
	update(value, tr) {
		return tr.effects.find((effect) => effect.is(format))?.value ?? (tr.selection || tr.docChanged ? '' : value);
	}
});

function closingMark(state: EditorState, pos: number) {
	const node = syntaxTree(state).resolveInner(pos, 1);
	if (node.from !== pos || node.parent?.to !== node.to || (node.name === 'CodeMark' && node.parent.name !== 'InlineCode') || !['EmphasisMark', 'CodeMark'].includes(node.name)) return '';
	return state.sliceDoc(pos, node.to);
}

export function activeFormats(state: EditorState) {
	const mark = state.field(pending, false);
	if (mark === undefined) return;
	const { from, to } = state.selection.main;
	const active = new Set<Command>();
	if (mark) active.add(mark === '**' ? toggleBold : mark === '*' ? toggleItalic : toggleCode);
	for (let node = syntaxTree(state).resolveInner(from, 1); node.parent; node = node.parent) {
		if (node.to < to) continue;
		if (node.name === 'StrongEmphasis') active.add(toggleBold);
		if (node.name === 'Emphasis') active.add(toggleItalic);
		if (node.name === 'InlineCode') active.add(toggleCode);
	}
	return active;
}

function toggleWrap(mark: string): Command {
	return (view) => {
		const { state } = view;
		const { head, empty } = state.selection.main;
		const active = state.field(pending, false);
		if (active !== undefined && empty && state.selection.ranges.length === 1) {
			if (closingMark(state, head) === mark) view.dispatch({ selection: { anchor: head + mark.length } });
			else view.dispatch({ effects: format.of(active === mark ? '' : mark) });
			return true;
		}
		view.dispatch(
			state.changeByRange((range) => {
				const text = state.sliceDoc(range.from, range.to);
				if (active !== undefined && text.length > 2 * mark.length && text.startsWith(mark) && text.endsWith(mark)) {
					const inner = text.slice(mark.length, -mark.length);
					return {
						changes: { from: range.from, to: range.to, insert: inner },
						range: EditorSelection.range(range.from, range.from + inner.length)
					};
				}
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

// Deleting the edge of a styled run must leave its delimiters balanced, even at the last character.
function deleteEdge(backward: boolean): Command {
	return (view) => {
		const { state } = view;
		const { head, empty } = state.selection.main;
		if (!empty || state.selection.ranges.length !== 1) return false;
		const tree = syntaxTree(state);
		for (const side of [-1, 1] as const) {
			const edge = tree.resolveInner(head, side);
			const run = edge.parent;
			if (!run || !['EmphasisMark', 'CodeMark'].includes(edge.name) || !['Emphasis', 'StrongEmphasis', 'InlineCode'].includes(run.name)) continue;
			if (backward ? edge.to !== run.to : edge.from !== run.from) continue;
			if (run.firstChild?.nextSibling?.from !== run.lastChild?.from) return false;
			const start = run.firstChild!.to;
			const end = run.lastChild!.from;
			const text = state.sliceDoc(start, end);
			if (!text || text.includes('\n')) return false;
			const mark = state.sliceDoc(edge.from, edge.to);
			const cut = findClusterBreak(text, backward ? text.length : 0, !backward);
			const rest = backward ? text.slice(0, cut) : text.slice(cut);
			const inner = rest.trim();
			const spaces = rest.length - inner.length;
			const formatted = inner ? mark + inner + mark : '';
			const insert = backward ? formatted + rest.slice(inner.length) : rest.slice(0, spaces) + formatted;
			const inside = !!inner && !spaces && (backward ? head === end : head === start);
			const offset = inside ? mark.length : 0;
			view.dispatch({
				changes: { from: run.from, to: run.to, insert },
				selection: { anchor: run.from + (backward ? insert.length - offset : offset) },
				effects: backward && head === end && !inside ? format.of(mark) : [],
				userEvent: backward ? 'delete.backward' : 'delete.forward',
				scrollIntoView: true
			});
			return true;
		}
		return false;
	};
}

export const writeFormatting = [
	pending,
	Prec.highest(keymap.of([
		{ key: 'Mod-b', run: toggleBold },
		{ key: 'Mod-i', run: toggleItalic },
		{ key: 'Backspace', run: deleteEdge(true) },
		{ key: 'Delete', run: deleteEdge(false) }
	])),
	EditorState.transactionFilter.of((tr) => {
		const state = tr.startState;
		const { head, empty } = state.selection.main;
		if (!tr.isUserEvent('input.type') || !empty || state.selection.ranges.length !== 1) return tr;
		const closing = closingMark(state, head);
		const mark = state.field(pending) || closing;
		if (!mark) return tr;
		let replacement: TransactionSpec | undefined;
		tr.changes.iterChanges((from, to, fromB, toB, text) => {
			if (from !== head || from !== to || text.lines !== 1 || toB - fromB !== tr.newDoc.length - state.doc.length) return;
			// Markdown emphasis cannot end in whitespace. Keep spaces outside until the next word arrives.
			const input = text.toString();
			const end = input.trimEnd();
			const spaces = input.slice(end.length);
			const gap = closing ? '' : /\s*$/.exec(state.sliceDoc(state.doc.lineAt(head).from, head))![0];
			const previous = head - gap.length - mark.length;
			const resume = gap && previous >= 0 && closingMark(state, previous) === mark;
			if (closing && !spaces) return;
			const start = resume ? head - gap.length - mark.length : head;
			const prefix = resume ? gap : closing || !end ? '' : mark;
			const suffix = end || closing || resume ? mark : '';
			const insert = prefix + end + suffix + spaces;
			replacement = {
				changes: { from: start, to: head + closing.length, insert },
				selection: { anchor: start + insert.length - (spaces ? 0 : suffix.length) },
				effects: spaces ? format.of(mark) : [],
				scrollIntoView: true,
				userEvent: 'input.type'
			};
		});
		return replacement ?? tr;
	})
];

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
