import type { Chat, ClientMessage, Device, FoundSession, ServerMessage, Session } from '#lib/device.svelte.ts';
import ChatFinder from '#lib/shell/ChatFinder.svelte';
import { expect, test, vi } from 'vitest';
import { page } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';

const chat = (id: string, status: Chat['status'], title: string): Chat => ({
	id, owner: { project: 'p' }, rig: 'Claude', agent: 'claude-code', status, created: Date.now() * 1e6, title,
	context: null, tokens: null, queued: [], queueRevision: 0, todos: [], answeredQuestions: [], settings: {}
});
const session = (sessionId: string, title: string, project = { id: 'p', path: '/project' }): Session => ({ key: { agent: 'claude-code', store: '/claude', sessionId }, project, title, updatedAt: Date.now() });

const coverage = { indexed: 4, total: 4, stale: [], ended: 1, bytes: { index: 0, archive: 0 } };

function host(chats: Chat[] = []) {
	const sent: ClientMessage[] = [];
	const listeners = new Set<{ message(message: ServerMessage): void }>();
	const device = {
		send: (message: ClientMessage) => sent.push(message),
		listen: (listener: { message(message: ServerMessage): void }) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		}
	} as unknown as Device;
	const props = { label: 'History', history: true, search: { device, projectId: 'p', local: new Set<string>(), chats }, onchat: vi.fn(), onsession: vi.fn() };
	const reply = (message: ServerMessage) => listeners.forEach((listener) => listener.message(message));
	const requests = () => sent.filter((message) => message.type === 'sessions.list' && message.limit) as Extract<ClientMessage, { type: 'sessions.list' }>[];
	const listed = (index: number, sessions: Session[], next?: string) => {
		const { projectId, requestId } = requests()[index];
		reply({ type: 'sessions.listed', projectId, requestId, sessions, next, coverage });
	};
	return { props, sent, reply, requests, listed };
}

test('History loads near the end, deduplicates pages and ignores replies after refresh, search or a Project switch', async () => {
	const { props, requests, listed } = host();
	const view = await render(ChatFinder, props);
	const rows = Array.from({ length: 30 }, (_, i) => ({ ...session(String(i), `Session ${i}`), updatedAt: 100 - i }));
	listed(0, rows, 'older');
	const options = page.getByRole('option');
	await expect.element(options.nth(29)).toBeInTheDocument();
	expect(requests()).toHaveLength(1);
	options.nth(29).element().scrollIntoView();
	await expect.poll(() => requests()[1]?.cursor).toBe('older');
	listed(1, [rows[29], { ...session('30', 'Older'), updatedAt: 70 }], 'oldest');
	await expect.poll(() => requests()[2]?.cursor).toBe('oldest');
	expect(options.elements()).toHaveLength(31);
	listed(0, [{ ...rows[0], title: 'Refreshed' }, ...rows.slice(1)], 'fresh');
	await expect.poll(() => requests()[3]?.cursor).toBe('oldest');
	listed(2, [session('x', 'Late')]);
	expect(options.elements()).toHaveLength(31);
	await expect.element(options.first()).toMatchTextContent('Refreshed');
	await expect.element(options.nth(30)).toMatchTextContent('Older');
	await page.getByRole('combobox').fill('Late');
	listed(3, [session('y', 'Late')]);
	await expect.element(page.getByText('Late', { exact: true })).not.toBeInTheDocument();
	await page.getByRole('combobox').fill('');
	await expect.poll(() => requests()).toHaveLength(5);
	await view.rerender({ ...props, search: { ...props.search, projectId: 'q' } });
	await expect.poll(() => requests()[5]?.projectId).toBe('q');
	listed(5, [session('z', 'Current')]);
	listed(4, [session('w', 'Late')]);
	await expect.element(options).toMatchTextContent('Current');
});

test('History combines open titles and indexed excerpts once, local matches first', async () => {
	const opened = chat('a', 'done', 'Token design');
	const drawer = { ...chat('b', 'done', 'Token draft'), owner: 'drawer' as const };
	const { props, sent, reply, listed } = host([opened, drawer]);
	await render(ChatFinder, props);
	listed(0, [session('t', 'Tokenizer notes')]);
	await expect.element(page.getByRole('option')).toMatchTextContent('Tokenizer notes');
	await page.getByRole('combobox').fill('token');
	await expect.poll(() => sent.at(-1)).toMatchObject({ type: 'sessions.search', projectId: 'p', query: 'token' });
	const { searchId } = sent.at(-1) as Extract<ClientMessage, { type: 'sessions.search' }>;
	const results: FoundSession[] = [
		{ ...session('d', 'Search design'), chatId: 'a', matches: 3, excerpt: { who: 'agent', text: '… a trigram tokenizer grows', ranges: [[12, 21]] } },
		{ ...session('e', 'Sidebar perf', { id: 'q', path: '/work/botley' }), ended: 'aged', matches: 1, excerpt: { who: 'user', text: 'which tokenizer?', ranges: [[6, 15]] } }
	];
	reply({ type: 'sessions.found', searchId, results, coverage });

	const here = page.getByRole('group', { name: 'Sessions' }).getByRole('option');
	await expect.element(here.first()).toMatchTextContent(/Token design.*Open/);
	expect(here.first().element().textContent).toMatch(/Token design.*Claude Code … a trigram tokenizer grows\s*\+2/);
	expect(here.first().element().querySelector('mark')?.textContent).toBe('tokenizer');
	expect(here.elements().map((option) => option.textContent?.match(/Token design|Tokenizer notes/)?.[0])).toEqual(['Token design', 'Tokenizer notes']);
	const other = page.getByRole('group', { name: 'Other Projects' }).getByRole('option');
	expect(other.first().element().textContent).toMatch(/Token draft.*Drawer.*Open/);
	expect(other.nth(1).element().textContent).toMatch(/Sidebar perf.*botley.*Ended.*You which tokenizer\?/);
	await expect.element(other.nth(1)).not.toHaveAttribute('aria-disabled', 'true');
});
