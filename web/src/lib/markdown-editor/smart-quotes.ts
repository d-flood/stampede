import { isolateHistory } from '@codemirror/commands';
import { syntaxTree } from '@codemirror/language';
import type { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import type { SyntaxNode } from '@lezer/common';

type StraightQuote = '"' | "'";

const CURLY: Record<StraightQuote, { open: string; close: string }> = {
	'"': { open: '“', close: '”' },
	"'": { open: '‘', close: '’' }
};

const LITERAL_NODES = new Set([
	'FencedCode',
	'CodeBlock',
	'HTMLBlock',
	'CommentBlock',
	'ProcessingInstructionBlock',
	'Frontmatter',
	'InlineCode',
	'HTMLTag',
	'Comment',
	'LinkTitle',
	'Autolink'
]);

const INLINE_MARKS = new Set(['EmphasisMark', 'StrikethroughMark']);
const LINE_START = /^[\s>]*$/;
const OPENS_AFTER = /[\s([{\-–—“‘*_~]$/;

const ESCAPED = /\\$/;
const UNCLOSED_LINK_TARGET = /\]\([^)]*$/;
const UNCLOSED_HTML_TAG = /<[a-z!/?][^>]*$/i;
const LINK_REFERENCE_DEFINITION = /^[\s>]*\[[^\]^][^\]]*\]:\s/;

function insideLiteralNode(state: EditorState, pos: number) {
	for (let node: SyntaxNode | null = syntaxTree(state).resolveInner(pos, 1); node; node = node.parent) {
		if (LITERAL_NODES.has(node.name)) return true;
		// A bare URL swallows a quote typed at its end, which is far more often closing prose than part of the URL.
		if (node.name === 'URL' && node.to > pos + 1) return true;
	}
	return false;
}

function insideUnclosedCode(before: string) {
	let open = 0;
	for (const [run] of before.matchAll(/(?<!\\)`+/g)) {
		if (!open) open = run.length;
		else if (run.length === open) open = 0;
	}
	return open > 0;
}

function staysStraight(state: EditorState, pos: number, before: string) {
	return (
		insideLiteralNode(state, pos) ||
		// The parser reads these as plain text until they are closed.
		insideUnclosedCode(before) ||
		UNCLOSED_LINK_TARGET.test(before) ||
		UNCLOSED_HTML_TAG.test(before) ||
		LINK_REFERENCE_DEFINITION.test(before) ||
		ESCAPED.test(before)
	);
}

function opensQuote(state: EditorState, pos: number, before: string, open: string) {
	if (LINE_START.test(before)) return true;
	if (before.endsWith(open) || !OPENS_AFTER.test(before)) return false;
	const node = syntaxTree(state).resolveInner(pos, -1);
	return !(INLINE_MARKS.has(node.name) && node.parent?.to === pos);
}

export function curlyQuote(state: EditorState, pos: number, quote: StraightQuote) {
	const before = state.sliceDoc(state.doc.lineAt(pos).from, pos);
	if (staysStraight(state, pos, before)) return null;
	const { open, close } = CURLY[quote];
	return opensQuote(state, pos, before, open) ? open : close;
}

export const smartQuotes = EditorView.inputHandler.of((view, from, to, text, insert) => {
	if (text !== '"' && text !== "'") return false;
	const { main } = view.state.selection;
	if (from !== main.from || to !== main.to) return false;
	// Android keeps a composition open for ordinary typing, so only a change inside one counts there.
	if (/Android\b/.test(navigator.userAgent) ? view.composing : view.compositionStarted) return false;

	// Two steps, so that undo lands on the straight quote rather than removing it.
	view.dispatch(insert());
	// A transaction filter may have dropped the quote or moved it onto a new line.
	const at = view.state.selection.main.head - 1;
	if (view.state.sliceDoc(at, at + 1) !== text) return true;
	const curly = curlyQuote(view.state, at, text);
	if (curly) {
		view.dispatch({
			changes: { from: at, to: at + 1, insert: curly },
			selection: { anchor: at + 1 },
			annotations: isolateHistory.of('full'),
			userEvent: 'input.type'
		});
	}
	return true;
});
