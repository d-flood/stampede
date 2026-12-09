import { insertNewlineAndIndent, isolateHistory } from '@codemirror/commands';
import { insertNewlineContinueMarkup } from '@codemirror/lang-markdown';
import { syntaxTree } from '@codemirror/language';
import { EditorState, MapMode, Prec, StateEffect, StateField, type ChangeSpec } from '@codemirror/state';
import {
	Decoration,
	EditorView,
	ViewPlugin,
	WidgetType,
	keymap,
	type Command,
	type DecorationSet,
	type ViewUpdate
} from '@codemirror/view';
import type { SyntaxNode } from '@lezer/common';

type Align = 'left' | 'center' | 'right' | null;
// A row added by a command has no `from` yet and goes in after the line ending at `to`.
type Row = { from: number | null; to: number; prefix: string; cells: string[] };
// Row 1 is always the delimiter row.
type Table = { rows: Row[]; aligns: Align[]; columns: number };
type Spot = { row: number; column: number; offset: number };
type EnterAction =
	| { kind: 'make'; start: number; lead: string; cells: string[] }
	| { kind: 'row' | 'end'; table: Table; spot: Spot };

const MIN_WIDTH = 3;
const PIPE = /(?<!\\)\|/g;
const ROWS = new Set(['TableHeader', 'TableDelimiter', 'TableRow']);
const ROW_LEAD = /^(?:\s*> ?)*(?:\s*(?:[-*+]|\d+[.)]) )?\s*/;
const WIDE =
	/[\p{Emoji_Presentation}ᄀ-ᅟ⺀-〾ぁ-㏿㐀-䶿一-鿿ꀀ-꓏가-힣豈-﫿︰-﹏＀-｠￠-￦\u{20000}-\u{3fffd}]|️/u;
const graphemes = new Intl.Segmenter();

export function displayWidth(text: string) {
	let width = 0;
	for (const { segment } of graphemes.segment(text)) width += WIDE.test(segment) ? 2 : 1;
	return width;
}

function splitCells(text: string) {
	let inner = text.trim();
	if (inner.startsWith('|')) inner = inner.slice(1);
	if (/(?<!\\)\|$/.test(inner)) inner = inner.slice(0, -1);
	return inner.split(PIPE).map((cell) => cell.trim());
}

function alignOf(spec: string): Align {
	const left = spec.startsWith(':');
	const right = spec.endsWith(':');
	return left && right ? 'center' : right ? 'right' : left ? 'left' : null;
}

function rule(width: number, align: Align) {
	const left = align === 'left' || align === 'center' ? ':' : '';
	const right = align === 'right' || align === 'center' ? ':' : '';
	return left + '-'.repeat(width - left.length - right.length) + right;
}

function ancestor(state: EditorState, pos: number, side: -1 | 1, name: string) {
	for (let node: SyntaxNode | null = syntaxTree(state).resolveInner(pos, side); node; node = node.parent) {
		if (node.name === name) return node;
	}
	return null;
}

function tableAround(state: EditorState, pos: number) {
	return ancestor(state, pos, 1, 'Table') ?? ancestor(state, pos, -1, 'Table');
}

export function caretInTable(state: EditorState) {
	return tableAround(state, state.selection.main.head) !== null;
}

function readTable(state: EditorState, node: SyntaxNode): Table {
	const rows: Row[] = [];
	for (let child = node.firstChild; child; child = child.nextSibling) {
		if (!ROWS.has(child.name)) continue;
		const line = state.doc.lineAt(child.from);
		rows.push({
			from: child.from,
			to: line.to,
			prefix: state.sliceDoc(line.from, child.from),
			cells: splitCells(state.sliceDoc(child.from, line.to))
		});
	}
	const filled = (cells: string[]) => cells.findLastIndex((cell) => cell) + 1;
	const columns = Math.max(rows[0].cells.length, ...rows.slice(2).map((row) => filled(row.cells)));
	return { rows, aligns: rows[1]?.cells.map(alignOf) ?? [], columns };
}

function layout({ rows, aligns, columns }: Table) {
	const widths = Array.from({ length: columns }, (_, column) =>
		Math.max(MIN_WIDTH, ...rows.map((row, index) => (index === 1 ? 0 : displayWidth(row.cells[column] ?? ''))))
	);
	return rows.map((row, index) => {
		let text = '|';
		const starts: number[] = [];
		widths.forEach((width, column) => {
			const align = aligns[column] ?? null;
			const cell = index === 1 ? rule(width, align) : (row.cells[column] ?? '');
			const room = width - displayWidth(cell);
			const before = align === 'right' ? room : align === 'center' ? Math.floor(room / 2) : 0;
			text += ' '.repeat(1 + before);
			starts.push(text.length);
			text += `${cell}${' '.repeat(room - before)} |`;
		});
		return { text, starts };
	});
}

function spotAt(state: EditorState, table: Table, pos: number): Spot {
	const lineNumber = state.doc.lineAt(pos).number;
	const row = Math.max(0, table.rows.findIndex((each) => state.doc.lineAt(each.to).number === lineNumber));
	const { from, cells } = table.rows[row];
	if (from === null || pos <= from) return { row, column: 0, offset: 0 };

	const before = state.sliceDoc(from, pos);
	const pipes = [...before.matchAll(PIPE)];
	const column = pipes.length - (state.sliceDoc(from, from + 1) === '|' ? 1 : 0);
	if (column >= table.columns) {
		return { row, column: table.columns - 1, offset: cells[table.columns - 1]?.length ?? 0 };
	}
	const typed = before.slice((pipes.at(-1)?.index ?? -1) + 1).trimStart();
	return { row, column: Math.max(0, column), offset: Math.min(typed.length, cells[column]?.length ?? 0) };
}

function rewrite(state: EditorState, table: Table, spot: Spot, extra: ChangeSpec[] = []) {
	const lines = layout(table);
	const specs: ChangeSpec[] = [];
	table.rows.forEach((row, index) => {
		const { text } = lines[index];
		if (row.from === null) specs.push({ from: row.to, insert: `\n${row.prefix}${text}` });
		else if (state.sliceDoc(row.from, row.to) !== text) specs.push({ from: row.from, to: row.to, insert: text });
	});
	const changes = state.changes([...specs, ...extra]);
	const target = table.rows[spot.row];
	if (!target) return { changes };
	const { text, starts } = lines[spot.row];
	const start = target.from === null ? changes.mapPos(target.to, 1) - text.length : changes.mapPos(target.from, -1);
	const cell = spot.row === 1 ? '' : (target.cells[spot.column] ?? '');
	return { changes, selection: { anchor: start + starts[spot.column] + Math.min(spot.offset, cell.length) } };
}

function emptyRow(after: Row, columns: number): Row {
	return { from: null, to: after.to, prefix: after.prefix, cells: Array(columns).fill('') };
}

function endOf(table: Table, row: number, column: number): Spot {
	return { row, column, offset: table.rows[row].cells[column]?.length ?? 0 };
}

function tableCommand(change: (table: Table, spot: Spot) => Spot): Command {
	return (view) => {
		const { state } = view;
		const head = state.selection.main.head;
		const node = tableAround(state, head);
		if (!node) return false;
		const table = readTable(state, node);
		const spot = spotAt(state, table, head);
		const target = change(table, { ...spot, row: spot.row === 1 ? 0 : spot.row });
		view.dispatch({ ...rewrite(state, table, target), scrollIntoView: true, userEvent: 'input.table' });
		return true;
	};
}

export const nextCell = tableCommand((table, { row, column }) => {
	if (column + 1 < table.columns) return endOf(table, row, column + 1);
	const next = row === 0 ? 2 : row + 1;
	if (next >= table.rows.length) table.rows.push(emptyRow(table.rows.at(-1)!, table.columns));
	return endOf(table, next, 0);
});

export const previousCell = tableCommand((table, { row, column }) => {
	if (column > 0) return endOf(table, row, column - 1);
	if (row === 0) return endOf(table, 0, 0);
	return endOf(table, row === 2 ? 0 : row - 1, table.columns - 1);
});

export const addColumn = tableCommand((table, { row, column }) => {
	for (const each of table.rows) each.cells.splice(column + 1, 0, '');
	table.aligns.splice(column + 1, 0, null);
	table.columns++;
	return { row, column: column + 1, offset: 0 };
});

function headerCandidate(state: EditorState, pos: number) {
	const line = state.doc.lineAt(pos);
	const lead = ROW_LEAD.exec(line.text)![0];
	const rest = line.text.slice(lead.length);
	if (!rest.startsWith('|') || [...rest.matchAll(PIPE)].length < 2) return null;
	if (pos < line.from + line.text.trimEnd().length) return null;
	const start = line.from + lead.length;
	if (!ancestor(state, start, 1, 'Paragraph') || tableAround(state, start)) return null;
	const cells = splitCells(rest);
	return cells.some((cell) => cell) ? { start, lead, cells } : null;
}

function enterAction(state: EditorState): EnterAction | null {
	const { main } = state.selection;
	if (!main.empty) return null;
	const node = tableAround(state, main.head);
	if (!node) {
		const header = headerCandidate(state, main.head);
		return header && { kind: 'make', ...header };
	}
	const table = readTable(state, node);
	const spot = spotAt(state, table, main.head);
	const row = table.rows[spot.row];
	// At the very start of a table, Enter makes room above it as usual.
	if (spot.row === 0 && row.from !== null && main.head <= row.from) return null;
	const emptyLast = spot.row >= 3 && spot.row === table.rows.length - 1 && row.cells.every((cell) => !cell);
	return { kind: emptyLast ? 'end' : 'row', table, spot };
}

// Two steps, so that undo lands on the plain line break rather than removing it.
function makeTable(view: EditorView, start: number, lead: string, cells: string[]) {
	if (!insertNewlineContinueMarkup(view)) insertNewlineAndIndent(view);
	const continuation = lead.replace(/[^\s>]/g, ' ');
	const blank = (): Row => ({ from: 0, to: 0, prefix: continuation, cells: Array(cells.length).fill('') });
	const header = { ...blank(), prefix: '', cells };
	const lines = layout({ rows: [header, blank(), blank()], aligns: [], columns: cells.length });
	const insert = lines.map(({ text }, index) => (index ? continuation : '') + text).join('\n');
	view.dispatch({
		changes: { from: start, to: view.state.selection.main.head, insert },
		selection: { anchor: start + insert.length - lines[2].text.length + lines[2].starts[0] },
		scrollIntoView: true,
		annotations: isolateHistory.of('full'),
		userEvent: 'input.table'
	});
}

function endTable(view: EditorView, table: Table) {
	const empty = table.rows.pop()!;
	const line = view.state.doc.lineAt(empty.to);
	const blank = empty.prefix.trimEnd();
	const exit = { from: line.from, to: line.to, insert: `${blank}\n${empty.prefix}` };
	const { changes } = rewrite(view.state, table, { row: -1, column: 0, offset: 0 }, [exit]);
	view.dispatch({ changes, selection: { anchor: changes.mapPos(line.to, 1) }, scrollIntoView: true, userEvent: 'input' });
}

const tableEnter: Command = (view) => {
	const action = enterAction(view.state);
	if (!action) return false;
	if (action.kind === 'make') {
		makeTable(view, action.start, action.lead, action.cells);
		return true;
	}
	const { table, spot } = action;
	if (action.kind === 'end') {
		endTable(view, table);
		return true;
	}
	const at = Math.max(spot.row + 1, 2);
	table.rows.splice(at, 0, emptyRow(table.rows[at - 1], table.columns));
	view.dispatch({
		...rewrite(view.state, table, { row: at, column: 0, offset: 0 }),
		scrollIntoView: true,
		userEvent: 'input.table'
	});
	return true;
};

class HintWidget extends WidgetType {
	constructor(readonly kind: EnterAction['kind']) {
		super();
	}

	eq(other: HintWidget) {
		return other.kind === this.kind;
	}

	toDOM(view: EditorView) {
		const hint = document.createElement('span');
		hint.className = 'cm-table-hint';
		hint.setAttribute('aria-hidden', 'true');
		const offer = (key: string, label: string, command: Command, className: string) => {
			const button = document.createElement('button');
			button.type = 'button';
			button.tabIndex = -1;
			button.className = className;
			const kbd = document.createElement('kbd');
			kbd.textContent = key;
			button.append(kbd, label);
			button.addEventListener('mousedown', (event) => event.preventDefault());
			button.addEventListener('click', () => {
				command(view);
				view.focus();
			});
			hint.append(button);
		};
		const labels = { make: 'Make table', row: 'New row', end: 'End table' };
		offer('↵', labels[this.kind], tableEnter, 'cm-table-hint-enter');
		if (this.kind === 'row') offer('⇥', 'Next cell', nextCell, 'cm-table-hint-tab');
		return hint;
	}
}

function hintFor(view: EditorView) {
	if (!view.hasFocus) return Decoration.none;
	const action = enterAction(view.state);
	if (!action) return Decoration.none;
	const at = view.state.doc.lineAt(view.state.selection.main.head).to;
	return Decoration.set(Decoration.widget({ widget: new HintWidget(action.kind), side: 1 }).range(at));
}

const hints = ViewPlugin.fromClass(
	class {
		decorations: DecorationSet;

		constructor(view: EditorView) {
			this.decorations = hintFor(view);
		}

		update(update: ViewUpdate) {
			if (
				update.docChanged ||
				update.selectionSet ||
				update.focusChanged ||
				syntaxTree(update.state) !== syntaxTree(update.startState)
			) {
				this.decorations = hintFor(update.view);
			}
		}
	},
	{ decorations: (plugin) => plugin.decorations }
);

const setEditedTable = StateEffect.define<number | null>();

const editedTable = StateField.define<number | null>({
	create: () => null,
	update(start, tr) {
		for (const effect of tr.effects) if (effect.is(setEditedTable)) return effect.value;
		return start === null ? null : tr.changes.mapPos(start, -1, MapMode.TrackDel);
	}
});

// Pads only a table that was typed in, so merely visiting never rewrites someone's document.
const padOnLeave = EditorState.transactionFilter.of((tr) => {
	const { startState } = tr;
	if (tr.docChanged) {
		if (!tr.isUserEvent('input') && !tr.isUserEvent('delete')) return tr;
		const node = tableAround(startState, startState.selection.main.head);
		if (!node) return tr;
		return [tr, { effects: setEditedTable.of(tr.changes.mapPos(node.from, -1)), sequential: true }];
	}
	const start = startState.field(editedTable);
	if (start === null || !tr.selection?.main.empty) return tr;
	const node = tableAround(startState, start);
	const head = tr.selection.main.head;
	if (node && head >= node.from && head <= node.to) return tr;

	const clear = { effects: setEditedTable.of(null), sequential: true };
	if (!node) return [tr, clear];
	const { changes } = rewrite(startState, readTable(startState, node), { row: -1, column: 0, offset: 0 });
	return [tr, { ...clear, changes, annotations: isolateHistory.of('full') }];
});

const styles = EditorView.baseTheme({
	'.cm-table-hint': {
		display: 'inline-flex',
		gap: 'var(--markdown-space-1)',
		marginLeft: 'var(--markdown-space-3)',
		verticalAlign: '0.1em',
		whiteSpace: 'nowrap',
		userSelect: 'none'
	},
	'.cm-table-hint button': {
		position: 'relative',
		display: 'inline-flex',
		alignItems: 'center',
		gap: '0.3em',
		padding: '0 0.4em',
		border: '0',
		borderRadius: 'var(--markdown-radius-small)',
		background: 'var(--markdown-surface-raised)',
		color: 'var(--markdown-muted)',
		fontFamily: 'var(--markdown-font-ui)',
		fontSize: 'var(--markdown-font-size-small)',
		lineHeight: '1.5',
		cursor: 'pointer'
	},
	'.cm-table-hint button:hover': { background: 'var(--markdown-hover)' },
	'.cm-table-hint kbd': { color: 'var(--markdown-accent)', fontFamily: 'var(--markdown-font-ui)', fontWeight: '700' },
	'@media (pointer: coarse)': {
		'.cm-table-hint .cm-table-hint-tab': { display: 'none' },
		'.cm-table-hint button::after': { content: '""', position: 'absolute', inset: '-0.6rem -0.2rem' }
	}
});

export const tableHelper = [
	editedTable,
	padOnLeave,
	hints,
	styles,
	Prec.highest(keymap.of([{ key: 'Enter', run: tableEnter }, { key: 'Tab', run: nextCell, shift: previousCell }]))
];
