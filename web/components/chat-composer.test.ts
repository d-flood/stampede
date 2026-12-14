import ChatComposer from '#lib/chat/ChatComposer.svelte';
import type { Capabilities, Chat, Device, Request } from '#lib/device.svelte.ts';
import { expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';

const phone = matchMedia('(pointer: coarse) and (max-width: 767px)').matches;
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==';
const pixels = () => Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
const capabilities: Capabilities = { ready: false, forks: true, rewinds: true, compacts: true, models: [], efforts: [], speeds: [], ultracode: false, modes: [], commands: [], sideQuestions: false };

async function mount(overrides: Partial<Chat> = {}, props: { capabilities?: Capabilities } = {}) {
	const send = vi.fn();
	const chat: Chat = { id: crypto.randomUUID(), owner: { project: 'project' }, rig: 'Fake Claude', agent: 'claude-code', status: 'done', created: 0, context: null, tokens: null, queued: [], queueRevision: 0, todos: [], answeredQuestions: [], settings: {}, ...overrides };
	const view = await render(ChatComposer, {
		device: { send } as unknown as Device,
		chat,
		live: true,
		capabilities,
		settings: chat.settings,
		ready: false,
		choices: { model: [], effort: [], speed: [], ultracode: [], mode: [] },
		branches: [],
		history: [],
		shelling: false,
		onrun: vi.fn(),
		...props
	});
	return {
		view,
		send,
		chat,
		composer: view.getByRole('textbox', { name: 'Composer' }),
		attachments: view.getByLabelText('Attachments', { exact: true }),
		sendButton: view.getByRole('button', { name: 'Send', exact: true })
	};
}

function paste(composer: Element, files: { name: string; type?: string; size?: number }[], text = '') {
	const clipboardData = new DataTransfer();
	if (text) clipboardData.setData('text/plain', text);
	for (const file of files) clipboardData.items.add(new File([file.size === undefined ? pixels() : new Uint8Array(file.size)], file.name, { type: file.type ?? 'image/png' }));
	return composer.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
}

test('slash commands match substrings and select a prefix match first', async () => {
	const commands = ['code-review', 'lint', 'init'].map((name) => ({ name, description: '', hint: '' }));
	const { view, composer } = await mount({}, { capabilities: { ...capabilities, ready: true, commands } });
	const menu = view.getByRole('region', { name: 'Commands' });
	await composer.fill('/review');
	await expect.element(menu.getByRole('button', { name: /^\/code-review/ })).toBeVisible();
	await composer.fill('/in');
	await expect.element(menu.getByRole('button', { name: /^\/rewind/ })).toBeVisible();
	await expect.element(menu.getByRole('button', { name: /^\/init/ })).toBeVisible();
	await userEvent.keyboard('{Enter}');
	await expect.element(composer).toHaveValue('/init ');
});

test.skipIf(phone)('text paste stays native and pasted images can be removed', async () => {
	const { view, composer, attachments } = await mount();
	expect(paste(composer.element(), [], 'plain text')).toBe(true);
	expect(paste(composer.element(), [{ name: 'notes.txt', type: 'text/plain' }])).toBe(true);
	await expect.element(attachments).not.toBeInTheDocument();
	await composer.click();
	await navigator.clipboard.writeText('plain text\nsecond line');
	await userEvent.keyboard('{Control>}v{/Control}');
	await expect.element(composer).toHaveValue('plain text\nsecond line');
	paste(composer.element(), [{ name: 'remove.png' }]);
	await expect.element(view.getByRole('img', { name: 'remove.png' })).toBeVisible();
	await view.getByRole('button', { name: 'Remove remove.png', exact: true }).click();
	await expect.element(attachments).not.toBeInTheDocument();
});

test('pasted images share picker limits and reject overlapping reads', async () => {
	const { view, composer, attachments } = await mount();
	const alert = view.getByRole('alert');
	paste(composer.element(), [{ name: 'vector.svg', type: 'image/svg+xml' }]);
	await expect.element(alert).toHaveTextContent('Choose PNG, JPEG, GIF or WebP images.');
	paste(composer.element(), [{ name: 'large.png', size: 5 * 1024 * 1024 + 1 }]);
	await expect.element(alert).toHaveTextContent('Each image must be 5 MB or smaller.');
	paste(composer.element(), Array.from({ length: 5 }, (_, index) => ({ name: `${index}.png`, size: 4 * 1024 * 1024 + 1 })));
	await expect.element(alert).toHaveTextContent('Keep attachments under 20 MB per message.');
	await expect.element(attachments).not.toBeInTheDocument();
	await userEvent.upload(view.getByLabelText('Attach images', { exact: true }), new File([pixels()], 'picked.png', { type: 'image/png' }));
	await expect.element(view.getByRole('img', { name: 'picked.png' })).toBeVisible();
	const ten = Array.from({ length: 10 }, (_, index) => ({ name: `${index}.png` }));
	paste(composer.element(), ten);
	paste(composer.element(), ten);
	await expect.poll(() => attachments.element().querySelectorAll('img').length).toBe(11);
	await expect.element(view.getByRole('button', { name: 'Attach image', exact: true })).toBeEnabled();
	paste(composer.element(), Array.from({ length: 10 }, (_, index) => ({ name: `extra-${index}.png` })));
	await expect.element(alert).toHaveTextContent('Attach up to 20 images.');
	expect(attachments.element().querySelectorAll('img')).toHaveLength(11);
});

test.runIf(phone)('mobile attachment controls leave the previews unobscured', async () => {
	const { view, composer, attachments } = await mount();
	paste(composer.element(), [{ name: 'first.png' }, { name: 'second.png' }]);
	await expect.poll(() => attachments.element().querySelectorAll('img').length).toBe(2);
	const { innerWidth: width, innerHeight: height } = window;
	for (const narrow of [448, 320]) {
		await page.viewport(narrow, height);
		for (const name of ['first.png', 'second.png']) {
			const image = view.getByRole('img', { name, exact: true }).element().getBoundingClientRect();
			const remove = view.getByRole('button', { name: `Remove ${name}`, exact: true }).element().getBoundingClientRect();
			expect(Math.max(0, Math.min(image.right, remove.right) - Math.max(image.left, remove.left)) * Math.max(0, Math.min(image.bottom, remove.bottom) - Math.max(image.top, remove.top))).toBe(0);
			expect(remove.width).toBeGreaterThanOrEqual(48);
			expect(remove.height).toBeGreaterThanOrEqual(48);
		}
		expect(view.container.scrollWidth).toBeLessThanOrEqual(view.container.clientWidth);
	}
	await page.viewport(width, height);
	await view.getByRole('button', { name: 'Remove first.png', exact: true }).click();
	await expect.element(view.getByRole('img', { name: 'first.png', exact: true })).not.toBeInTheDocument();
	await expect.element(view.getByRole('img', { name: 'second.png', exact: true })).toBeVisible();
});

test('a cold prompt cache confirms before re-reading a large context', async () => {
	const expires = Date.now() - 3 * 24 * 60 * 60 * 1000;
	const { view, chat, send, composer, sendButton } = await mount({ context: { used: 512_000, window: 1_000_000, cache: { expires, then: 'cold' } } });
	if (!phone) await expect.element(view.getByRole('meter', { name: 'Context' })).toHaveAttribute('aria-valuetext', '512k / 1M (51%), cache cold');
	await composer.fill('Anything else?');
	await sendButton.click();
	const dialog = page.getByRole('dialog', { name: 'Cache cold' });
	await expect.element(dialog.getByText('The prompt cache expired 3 days ago, so this message re-reads all 512k tokens of context uncached.')).toBeVisible();
	expect(send).not.toHaveBeenCalled();
	await dialog.getByRole('button', { name: 'Cancel' }).click();
	await expect.element(dialog).not.toBeInTheDocument();
	await expect.element(composer).toHaveValue('Anything else?');
	await expect.element(composer).toHaveFocus();
	await sendButton.click();
	await dialog.getByRole('button', { name: 'Send anyway' }).click();
	await expect.element(dialog).not.toBeInTheDocument();
	await expect.element(composer).toHaveValue('');
	expect(send).toHaveBeenCalledExactlyOnceWith({ type: 'chat.send', chatId: chat.id, text: 'Anything else?', queue: false, images: [] });
});

test('a /btw draft or Ask as side question asks instead of steering, queueing or answering a request', async () => {
	const { view, send, chat, composer } = await mount({ status: 'working' }, { capabilities: { ...capabilities, sideQuestions: true } });
	const ask = view.getByRole('button', { name: 'Ask', exact: true });
	const askFromMenu = async (draft: string) => {
		await composer.fill(draft);
		await view.getByRole('button', { name: 'More', exact: true }).click();
		await page.getByRole('menuitem', { name: 'Ask as side question' }).click();
		await expect.element(composer).toHaveValue('');
	};
	await composer.fill('/btw what does that flag do?');
	await expect.element(view.getByRole('button', { name: 'Steer', exact: true })).not.toBeInTheDocument();
	await expect.element(view.getByRole('button', { name: 'Queue', exact: true })).not.toBeInTheDocument();
	await ask.click();
	await expect.element(composer).toHaveValue('');
	await askFromMenu('and the other flag?');
	const request: Request = { kind: 'command', id: 'approval', words: [['ls']], suggestion: [['ls']], sessionPrefixes: false };
	await view.rerender({ chat: { ...chat, status: 'waiting' }, request });
	await composer.fill('/btw and this?');
	await ask.click();
	await expect.element(composer).toHaveValue('');
	await askFromMenu('and that?');
	expect(send.mock.calls).toEqual([
		[{ type: 'chat.sideQuestion', chatId: chat.id, question: 'what does that flag do?' }],
		[{ type: 'chat.sideQuestion', chatId: chat.id, question: 'and the other flag?' }],
		[{ type: 'chat.sideQuestion', chatId: chat.id, question: 'and this?' }],
		[{ type: 'chat.sideQuestion', chatId: chat.id, question: 'and that?' }]
	]);
	await view.rerender({ capabilities });
	await composer.fill('/btw before the first message?');
	await ask.click();
	expect(send).toHaveBeenCalledTimes(4);
});

test('a recognized leading command is marked exactly over its text', async () => {
	const { view, composer } = await mount();
	await composer.fill('/frobnicate the parser');
	await expect.element(view.getByRole('button', { name: 'Send', exact: true })).toBeVisible();
	expect(view.container.querySelector('mark')).toBeNull();
	await composer.fill('/compact ');
	await expect.element(view.getByText(/free up context/)).toBeVisible();
	const mark = view.container.querySelector('mark')!;
	const [pill, box, field, pad] = [mark.getBoundingClientRect(), composer.element().getBoundingClientRect(), getComputedStyle(composer.element()), parseFloat(getComputedStyle(mark).paddingLeft)];
	const measure = document.createElement('canvas').getContext('2d')!;
	measure.font = field.font;
	expect(Math.abs(pill.left + pad - (box.left + parseFloat(field.borderLeftWidth) + parseFloat(field.paddingLeft)))).toBeLessThan(1);
	expect(Math.abs(pill.width - 2 * pad - measure.measureText('/compact').width)).toBeLessThan(1);
	expect(Math.abs((pill.top + pill.bottom) / 2 - (box.top + box.bottom) / 2)).toBeLessThan(1);
});

test('working composer hides Queue and Steer until a draft is entered and phone context opens a popover', async () => {
	const { view, composer } = await mount({
		status: 'working',
		context: { used: 12_000, window: 200_000 },
		tokens: { input: 8_400, output: 1_200 },
		settings: { model: 'opus', effort: 'high', mode: 'auto' }
	});
	await expect.element(view.getByRole('button', { name: 'Interrupt', exact: true })).toBeVisible();
	await expect.element(view.getByRole('button', { name: 'Queue', exact: true })).not.toBeInTheDocument();
	await expect.element(view.getByRole('button', { name: 'Steer', exact: true })).not.toBeInTheDocument();
	await composer.fill('Check contrast');
	await expect.element(view.getByRole('button', { name: 'Interrupt', exact: true })).toBeVisible();
	await expect.element(view.getByRole('button', { name: 'Queue', exact: true })).toBeEnabled();
	await expect.element(view.getByRole('button', { name: 'Steer', exact: true })).toBeEnabled();
	if (phone) {
		await view.getByRole('button', { name: 'Context: 12k / 200k (6%)', exact: true }).click();
		const dialog = page.getByRole('dialog', { name: 'Context', exact: true });
		await expect.element(dialog.getByText('12k / 200k (6%)')).toBeVisible();
		await expect.element(dialog.getByText('8k in · 1k out')).toBeVisible();
	}
});

test('the model popover keeps the active model visible as choices load above the Composer', async () => {
	const onrun = vi.fn();
	const { view, composer } = await mount({ settings: { model: 'opus' } });
	view.container.style.cssText = 'position: fixed; inset: auto 0 10rem';
	const chip = view.getByRole('button', { name: /^Model:/ });
	await expect.element(chip).toHaveAccessibleName('Model: opus');
	await chip.click();
	const menu = page.getByRole('dialog', { name: 'Model and effort' });
	const above = () => expect.poll(() => menu.element().getBoundingClientRect().bottom <= chip.element().getBoundingClientRect().top).toBe(true);
	await expect.element(menu.getByRole('status')).toHaveTextContent('Loading models…');
	await above();
	const models = [
		{ value: 'default', label: 'Default (Opus 5.5)' },
		{ value: 'opus', label: 'Opus 5.5', detail: 'latest' },
		{ value: 'fable', label: 'Fable 5.2', detail: 'latest' },
		{ value: 'claude-opus-5', label: 'Opus 5' },
		{ value: 'claude-fable-5-1', label: 'Fable 5.1' }
	];
	await view.rerender({ choices: { model: models, effort: [], speed: [], ultracode: [], mode: [] }, onrun });
	await expect.element(view.getByRole('button', { name: 'Model: Opus 5.5', exact: true })).toBeVisible();
	await expect.element(menu.getByRole('button', { name: 'Fable 5.2 latest' })).toBeVisible();
	await expect.element(menu.getByRole('status')).not.toBeInTheDocument();
	await above();
	await menu.getByRole('button', { name: 'All models' }).click();
	await menu.getByRole('button', { name: 'Fable 5.1' }).click();
	expect(onrun).toHaveBeenLastCalledWith('model', 'claude-fable-5-1');
	await view.rerender({ settings: { model: 'claude-fable-5-1' } });
	await menu.getByRole('button', { name: 'Show fewer' }).click();
	await expect.element(menu.getByRole('button', { name: 'Fable 5.1' })).toHaveAttribute('aria-pressed', 'true');
	await userEvent.keyboard('{Escape}');
	await composer.click();
	await composer.fill('/model claude-fable');
	await expect.element(view.getByRole('region', { name: 'Commands' }).getByRole('button', { name: 'Fable 5.1 current', exact: true })).toBeVisible();
	await composer.fill('/model Opus 5');
	await userEvent.keyboard('{Enter}');
	expect(onrun).toHaveBeenLastCalledWith('model', 'claude-opus-5');
	await composer.fill('/model Fable 5.2');
	await view.getByRole('button', { name: 'Run', exact: true }).click();
	expect(onrun).toHaveBeenLastCalledWith('model', 'fable');
	await view.rerender({ settings: { model: 'opus' }, ready: true, choices: { model: [], effort: [], speed: [], ultracode: [], mode: [] } });
	await view.getByRole('button', { name: 'Model: opus', exact: true }).click();
	await expect.element(menu.getByText('No models available')).toBeVisible();
	await expect.element(menu.getByRole('status')).not.toBeInTheDocument();
});
