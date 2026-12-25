import { updateAssistants } from '#lib/assistants.svelte.ts';
import { updateMeaning, type Fact, type Known } from '#lib/memory.svelte.ts';
import Memory from '#lib/memory/Memory.svelte';
import { expect, onTestFinished, test, vi } from 'vitest';
import { render } from 'vitest-browser-svelte';

const fact: Fact = { id: 'tomatoes', revision: 1, content: 'Grows tomatoes.', category: 'fact', importance: 2, origin: 'explicit', pinned: false, withheld: false, core: true, createdAt: 0, updatedAt: 0, sources: [], earlier: [] };
const start: Known = { taught: 1, documents: [{ role: 'soul', path: '/identity/SOUL.md', content: 'Dry wit.', revision: 1 }], facts: [fact], used: 40, limit: 4000, factLimit: 500, path: '/identity/MEMORY.md' };

test('an edit on another Device keeps what the user is typing, and is replaced only once they have seen it', async () => {
	let current = start;
	const sent: [string, unknown][] = [];
	vi.spyOn(globalThis, 'fetch').mockImplementation(async (url, init) => {
		if (!init?.method) return Response.json(current);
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
		if (!init?.method) return Response.json(start);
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
