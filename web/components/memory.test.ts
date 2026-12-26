import { updateAssistants } from '#lib/assistants.svelte.ts';
import { updateMeaning, type Consolidation, type Fact, type Known } from '#lib/memory.svelte.ts';
import Memory from '#lib/memory/Memory.svelte';
import { expect, onTestFinished, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';

const fact: Fact = { id: 'tomatoes', revision: 1, content: 'Grows tomatoes.', category: 'fact', importance: 2, origin: 'explicit', pinned: false, withheld: false, core: true, createdAt: 0, updatedAt: 0, sources: [], earlier: [] };
const start: Known = { taught: 1, documents: [{ role: 'soul', path: '/identity/SOUL.md', content: 'Dry wit.', revision: 1 }], facts: [fact], used: 40, limit: 4000, factLimit: 500, path: '/identity/MEMORY.md' };

const off: Consolidation = { status: 'off', revision: 0, used: 0, waiting: 0, running: false, held: false, suggestions: [] };
const answer = (url: unknown, known: Known, consolidation = off) => Response.json(String(url).startsWith('/api/home/memory/consolidation') ? consolidation : known);

test('an edit on another Device keeps what the user is typing, and is replaced only once they have seen it', async () => {
	let current = start;
	const sent: [string, unknown][] = [];
	vi.spyOn(globalThis, 'fetch').mockImplementation(async (url, init) => {
		if (!init?.method) return answer(url, current);
		sent.push([String(url), JSON.parse(String(init.body))]);
		return new Response(null, { status: 204 });
	});
	const change = (next: Partial<Known>) => {
		current = { ...current, ...next, taught: current.taught + 1 };
		updateAssistants([{ id: 'home', scope: 'home', defaultRig: 'Claude', revision: 1, threads: [], taught: current.taught }]);
	};
	onTestFinished(() => updateAssistants([]));
	const view = await render(Memory, { onsource: () => {} });

	const soul = view.getByRole('group', { name: 'Personality' });
	await soul.getByRole('button', { name: 'Edit' }).click();
	await soul.getByLabelText('Text', { exact: true }).fill('Dry wit, briefly.');
	change({ documents: [{ ...start.documents[0], content: 'Warm.', revision: 2 }] });
	await expect.element(soul.getByRole('region', { name: 'SOUL.md now' })).toHaveTextContent('Warm.');
	await expect.element(soul.getByRole('button', { name: 'Save' })).not.toBeInTheDocument();
	await soul.getByRole('button', { name: 'Keep editing mine' }).click();
	await soul.getByRole('button', { name: 'Save' }).click();
	expect(sent.pop()).toEqual(['/api/home/identity/soul', { content: 'Dry wit, briefly.', revision: 2 }]);

	const core = view.getByRole('region', { name: 'Core memory' });
	await core.getByRole('button', { name: 'Correct' }).click();
	const correction = core.getByLabelText('Correction');
	await correction.fill('Grows beans.');
	change({ facts: [{ ...fact, revision: 2, content: 'Grows heirloom tomatoes.' }] });
	await expect.element(core.getByRole('alert')).toMatchTextContent(/It now says “Grows heirloom tomatoes.”/);
	await expect.element(core.getByRole('button', { name: 'Save' })).not.toBeInTheDocument();
	await core.getByRole('button', { name: 'Keep editing mine' }).click();
	change({ facts: [] });
	await expect.element(core.getByRole('alert')).toMatchTextContent(/This was forgotten elsewhere/);
	await expect.element(correction).toHaveValue('Grows beans.');
	expect(sent).toEqual([]);

	change({ facts: [{ ...fact, id: 'walks', content: 'Enjoys long walks.', origin: 'inferred', core: false }] });
	const guess = view.getByRole('group', { name: 'Enjoys long walks.' });
	await guess.getByRole('button', { name: 'Confirm' }).click();
	expect(sent.pop()).toEqual(['/api/home/memory/facts/walks', { action: 'confirm', revision: 1 }]);
});

test('recall by meaning says what it downloads before it does, and admits when it only matches words', async () => {
	const sent: [string, unknown][] = [];
	vi.spyOn(globalThis, 'fetch').mockImplementation(async (url, init) => {
		if (!init?.method) return answer(url, start);
		sent.push([String(url), JSON.parse(String(init.body))]);
		return new Response(null, { status: 204 });
	});
	const model = { key: 'first', name: 'potion', author: 'Minish Lab', license: 'MIT', page: 'https://models.test/potion', bytes: 3 << 20, folder: '/data/meaning/first' };
	onTestFinished(() => updateMeaning(undefined));
	updateMeaning({ model, state: 'off' });
	const view = await render(Memory, { onsource: () => {} });
	const section = view.getByRole('region', { name: 'Recall by meaning' });
	for (const shown of ['potion', 'Minish Lab', '3.0 MB', 'MIT license', '/data/meaning/first', 'nothing is downloaded']) await expect.element(section).toMatchTextContent(new RegExp(shown));
	expect(sent).toEqual([]);
	await section.getByRole('button', { name: 'Download and turn on' }).click();
	expect(sent.pop()).toEqual(['/api/home/memory/meaning', { model: 'first' }]);

	updateMeaning({ model, state: 'downloading', percent: 40 });
	await expect.element(section.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '40');
	await section.getByRole('button', { name: 'Cancel' }).click();
	expect(sent.pop()).toEqual(['/api/home/memory/meaning', { model: null }]);

	updateMeaning({ model: { ...model, key: 'second' }, state: 'unavailable', reason: 'The model isn’t on this Host.' });
	await expect.element(section.getByRole('status')).toMatchTextContent(/isn’t on this Host. Home matches by shared words for now/);
	await section.getByRole('button', { name: 'Download again' }).click();
	expect(sent.pop()).toEqual(['/api/home/memory/meaning', { model: 'second' }]);
});

test('a suggestion made from an older memory never replaces it unseen, and the user sees and stops what consolidation spends', async () => {
	const pinned = { ...fact, revision: 2, pinned: true };
	let current: Consolidation = {
		status: 'on', revision: 3, rig: 'Claude', turns: 2, days: 7, used: 2, freeAt: 1_800_000_000_000, waiting: 1, nextAt: 1_800_000_000_000, running: false, held: false,
		last: { state: 'learned', at: 0, rig: 'Claude', spent: true, messages: 3, tokens: { input: 900, output: 40 }, changes: [{ kind: 'learned', memory: 'cello', content: 'Plays the cello.' }, { kind: 'suggested', memory: fact.id }] },
		suggestions: [{ memory: fact.id, revision: 1, content: 'Grows tomatoes.', suggested: 'Grows beans.', pinned: false, source: 'thread', label: 'General' }]
	};
	const sent: [string, unknown][] = [];
	vi.spyOn(globalThis, 'fetch').mockImplementation(async (url, init) => {
		if (!init?.method) return answer(url, { ...start, facts: [pinned] }, current);
		sent.push([String(url), JSON.parse(String(init.body))]);
		if (sent.length > 1) return new Response(null, { status: 204 });
		current = { ...current, suggestions: [{ ...current.suggestions[0], revision: 2, content: 'Grows heirloom tomatoes.', pinned: true }] };
		return new Response('This memory changed since you saw it.', { status: 409 });
	});
	const view = await render(Memory, { onsource: () => {} });

	const conflict = view.getByRole('region', { name: 'Needs review' }).getByRole('group', { name: 'A memory may be out of date' });
	await conflict.getByRole('button', { name: 'Use the suggestion' }).click();
	await expect.element(conflict.getByRole('alert')).toHaveTextContent('This memory changed since you saw it.');
	await expect.element(conflict).toMatchTextContent(/You pinned.*Grows heirloom tomatoes..*Grows beans./);
	await conflict.getByRole('button', { name: 'Keep it as it is' }).click();
	expect(sent).toEqual([[`/api/home/memory/suggestions/${fact.id}`, { revision: 1, suggested: 'Grows beans.', accept: true }], [`/api/home/memory/suggestions/${fact.id}`, { revision: 2, suggested: 'Grows beans.', accept: false }]]);

	const section = view.getByRole('region', { name: 'Memory consolidation' });
	for (const shown of ['1 new message waits for a free turn', '2 of 2 turns used in the last 7 days, on Claude', '1 turn for 3 messages · 940 tokens', 'Learned: Plays the cello.', 'Left for you to decide']) await expect.element(section).toMatchTextContent(new RegExp(shown));
	await section.getByRole('button', { name: 'Turn off' }).click();
	expect(sent.pop()).toEqual(['/api/home/memory/consolidation', { action: 'off' }]);
});
