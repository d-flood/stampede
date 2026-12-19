import { createServer } from 'vite';
import { test as base, expect } from './fixtures.ts';
import { newTab, openProject, openSettings, showSidebar, shellPrompt, terminalCommand } from './shell.ts';
import { writeFileSync, readFileSync, mkdirSync, appendFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import type { Page, Locator } from '@playwright/test';

const scene: string = 'SCENE';
const out = process.env.PAPER_PURSUIT!;
const example = process.env.PAPER_EXAMPLE!;
const sizes: Record<string, number[]> = {
	split: [1024, 576, 1.875],
	question: [814, 741, 2],
	controls: [951, 802, 1],
	pair: [1440, 920, 1.5],
	design: [1080, 648, 1.875],
	devices: [1180, 745, 1.25],
};
const [width, height, deviceScaleFactor] = sizes[scene];
const test = base.extend<{}, { projectTemplate: string }>({
	projectTemplate: [
		async ({ projectTemplate }, use) => {
			const config = projectTemplate + '/config.toml';
			const [header, ...rigs] = readFileSync(config, 'utf8').split('[[rig]]');
			function rig(fake: string, name: string, fixture: string) {
				const source = rigs.find((r) => r.includes('"' + fake + '"'));
				if (!source?.includes('simple-turn')) throw Error('Missing ' + fake + ' test rig');
				return '[[rig]]' + source.replace(fake, name).replace('"simple-turn"', JSON.stringify(fixture));
			}
			writeFileSync(
				config,
				header +
					rig('Fake Claude', 'Claude Code', out + scene + '.jsonl') +
					rig('Fake Codex', 'Codex', example + '../capture/codex.jsonl'),
			);
			await use(projectTemplate);
		},
		{ scope: 'worker' },
	],
});
test.use({
	viewport: { width, height },
	deviceScaleFactor,
	colorScheme: scene === 'split' ? 'dark' : 'light',
	reducedMotion: 'no-preference',
});
test('Paper Pursuit ' + scene + ' @desktop', async ({ page, browser, baseURL }) => {
	test.setTimeout(120000);
	const sandbox = process.env.STAMPEDE_E2E_ROOT!;
	const root = sandbox + '/projects/nightlight';
	mkdirSync(root);
	let current = page;
	let log = '';
	const mark = (name: string, x = 0, y = 0) =>
		appendFileSync(log, JSON.stringify({ name, x, y, t: Date.now() }) + '\n');
	const wait = (n: number) => current.waitForTimeout(n);
	async function record(p: Page, shot: string, actions: () => Promise<void>) {
		current = p;
		const dir = out + shot + '/';
		mkdirSync(dir, { recursive: true });
		log = dir + 'events';
		writeFileSync(log, '');
		let active = true;
		const loop = async () => {
			for (let i = 0; active; i++) {
				const t = Date.now();
				const bytes = await p.screenshot({ type: 'jpeg', quality: 96 });
				const name = i + '.jpg';
				writeFileSync(dir + name, bytes);
				appendFileSync(log, JSON.stringify({ name, t: (Date.now() + t) / 2 }) + '\n');
				await p.waitForTimeout(Math.max(4, 39 - Date.now() + t));
			}
		};
		const running = loop().catch((error) => error);
		try {
			await actions();
		} finally {
			active = false;
			const error = await running;
			if (error) throw error;
		}
	}
	const click = async (l: Locator, n: string) => {
		await l.waitFor({ state: 'visible', timeout: 7000 });
		const box = (await l.boundingBox())!;
		const x = box.x + box.width * 0.48,
			y = box.y + box.height * 0.5;
		if (current === page) {
			await current.mouse.move(x, y, { steps: 8 });
			await wait(200);
		}
		mark(n, x, y);
		await l.click();
		if (scene !== 'question' && scene !== 'controls') await wait(440);
	};
	const btn = (n: string) => current.getByRole('button', { name: n, exact: true });
	const composer = () => current.getByRole('textbox', { name: 'Composer' });
	const type = async (l: Locator, msg: string, n: string) => {
		await l.focus();
		mark('type' + n);
		await l.pressSequentially(msg, { delay: 42 });
		mark('finish' + n);
		await wait(330);
	};
	if (scene === 'devices') {
		const root = process.env.STAMPEDE_E2E_ROOT! + '/projects/nightlight/.stampede/artifacts/bedtime';
		mkdirSync(root, { recursive: true });
		writeFileSync(
			root + '/index.html',
			readFileSync(example + 'ready.html', 'utf8')
				.replaceAll('CHILD', 'Leo')
				.replaceAll('SCENE', 'Forest')
				.replaceAll('FIREFLIES', '35')
				.replaceAll('PERIOD', '2.4'),
		);
		for (const [name, width, height, mobile] of [
			['chrome', 1180, 745, false],
			['fire', 740, 1024, true],
			['cell', 390, 780, true],
		] as const) {
			const page = await browser.newPage({
				baseURL,
				viewport: { width, height },
				isMobile: mobile,
				hasTouch: mobile,
				deviceScaleFactor: 1.25,
				colorScheme: 'dark',
				reducedMotion: 'no-preference',
			});
			await openProject(page, 'nightlight');
			const sidebar = await showSidebar(page);
			const tab = sidebar.getByRole('radio', { name: 'Artifacts' });
			if (await tab.isVisible()) await tab.click();
			const open = sidebar
				.getByRole('list', { name: 'Artifacts' })
				.getByRole('button', { name: 'Bedtime', exact: true });
			await open.click({ timeout: 6000 });
			const view = page.getByRole('region', { name: 'Bedtime', exact: true }).frameLocator('iframe');
			await expect(view.getByRole('heading')).toHaveText('Good night, Leo', { timeout: 4000 });
			await page.waitForTimeout(650);
			const dest = out + name;
			mkdirSync(dest, { recursive: true });
			for (let i = 0; i < 35; i++) {
				await page.screenshot({ path: dest + '/' + i + '.jpg', quality: 95 });
				await page.waitForTimeout(31);
			}
			await page.close();
		}
		return;
	}
	if (scene === 'pair') {
		await page.route('**/api/stampede-browser', (route) =>
			route.fulfill({
				json: {
					browseInstalled: true,
					browserName: 'Chrome',
					extensionAdded: true,
					paired: true,
					storeUrl: '',
					defaultBrowser: 'Host',
					remoteRefusal: null,
					remotes: [{ name: 'Studio laptop', paired: true }],
				},
			}),
		);
		await page.route('**/api/stampede-browser/default', (route) =>
			route.fulfill({
				json: {
					browseInstalled: true,
					browserName: 'Chrome',
					extensionAdded: true,
					paired: true,
					storeUrl: '',
					defaultBrowser: 'Studio laptop',
					remoteRefusal: null,
					remotes: [{ name: 'Studio laptop', paired: true }],
				},
			}),
		);

		await openProject(page, 'nightlight');
		return record(page, scene, async () => {
			await openSettings(page, 'Browser');
			await wait(830);
			mark('browser');
			await wait(1080);
			mark('pickRemote');
			await page.getByRole('combobox', { name: 'Default browser' }).selectOption('Studio laptop');
			await wait(1290);
			mark('away');
			await wait(420);
		});
	}
	if (scene === 'question' || scene === 'controls') {
		const output = execFileSync(
			process.env.STAMPEDE_E2E_BINARY!,
			['chat-tools', '--data-dir', sandbox + '/data'],
			{
				input:
					JSON.stringify({
						id: 1,
						method: 'tools/call',
						params: {
							name: 'render_media',
							arguments: { path: process.env.PAPER_CLIP!, title: 'Moon animation' },
						},
					}) + '\n',
			},
		);
		const asset = JSON.parse(output.toString()).result.structuredContent;
		writeFileSync(
			out + scene + '.jsonl',
			readFileSync(out + 'template', 'utf8').replace('"ASSET-STRING"', JSON.stringify(JSON.stringify(asset))),
		);

		await openProject(page, 'nightlight');
		await newTab(page, 'Claude Code');
		return record(page, scene, async () => {
			const composer = page.getByRole('textbox', { name: 'Composer' });
			mark('compose');
			await composer.pressSequentially('Build a bedtime app with a moon.', { delay: 38 });
			await wait(280);
			await click(page.getByRole('button', { name: 'Send', exact: true }), 'send');
			const card = page.getByRole('region', { name: 'Question', exact: true });
			await wait(1950);
			await click(card.getByText('Rock gently', { exact: true }), 'rock');
			await wait(1050);
			await click(card.locator('[data-send]'), 'accept');
			const video = page.locator('video').first();
			await wait(1660);
			await video.waitFor({ timeout: 4200 });
			await expect.poll(() => video.evaluate((el: HTMLVideoElement) => el.readyState)).toBeGreaterThanOrEqual(2);
			await wait(780);
			await video.evaluate((el: HTMLVideoElement) => el.play());
			mark('play');
			if (scene === 'question') {
				await wait(3650);
				return;
			}
			await wait(1975);

			const sky = page.getByRole('region', { name: 'Night sky' }).frameLocator('iframe');
			const stars = sky.getByRole('switch', { name: 'Stars' });
			const aurora = sky.getByRole('switch', { name: 'Aurora' });
			const slider = sky.getByRole('slider', { name: 'Moonlight' });
			await stars.waitFor({ timeout: 7600 });
			await wait(2550);
			await click(stars, 'stars');
			await expect(stars).toBeChecked();
			await wait(620);
			await click(aurora, 'aurora');
			await expect(aurora).toBeChecked();
			await wait(550);
			const box = (await slider.boundingBox())!;
			const y = box.y + box.height / 2;
			const x = (fraction: number) => box.x + 8 + fraction * (box.width - 16);
			await page.mouse.move(x(0.25), y);
			mark('dim', x(0.25), y);
			await page.mouse.down();
			await page.mouse.move(x(0.95), y, { steps: 40 });
			await page.mouse.up();
			mark('bright');
			await expect(slider).toHaveValue('95');
			await wait(1300);
		});
	}
	const git = (...args: string[]) =>
		execFileSync('git', [
			'-C',
			root,
			'-c',
			'user.name=stampede',
			'-c',
			'user.email=e2e@stampede.invalid',
			'-c',
			'commit.gpgsign=false',
			...args,
		]);
	git('init', '-q', '-b', 'main');
	git('config', 'user.name', 'Dad');
	git('config', 'user.email', 'dad@example.invalid');
	git('config', 'commit.gpgsign', 'false');
	for (const file of ['moon.js', 'moon.test.js', 'Nightlight.md', 'sky.css', 'index.html'])
		writeFileSync(root + '/' + file, readFileSync(example + file));
	git('add', '.');
	git('commit', '-qm', 'Build Nightlight');
	writeFileSync(root + '/sky.css', readFileSync(root + '/sky.css', 'utf8').replace('coral', 'midnightblue'));
	writeFileSync(
		root + '/Nightlight.md',
		readFileSync(root + '/Nightlight.md', 'utf8').replace('A quiet sky.', 'A quiet sky. A **rocking moon**.'),
	);
	writeFileSync(root + '/.gitignore', '.stampede/artifacts/*.state/\n');
	git('add', '.');
	git('commit', '-qm', 'Set the sky to midnight blue');
	await openProject(page, 'nightlight');

	if (scene === 'split') {
		return record(page, scene, async () => {
			await click(btn('Claude Code'), 'startClaude');
			await type(composer(), 'Build a bedtime Artifact with a rocking moon.', 'moon');
			await click(btn('Send'), 'sendMoon');
			await click(btn('New Tab'), 'newAgent');
			await click(page.getByRole('menuitem', { name: 'Codex', exact: true }), 'startCodex');
			await page.keyboard.press('Control+;');
			await wait(340);
			mark('split');
			await page.keyboard.press('s');
			await wait(950);
			const two = composer().last();
			await type(two, 'Check the sleep timer for edge cases.', 'timer');
			await click(btn('Send').last(), 'sendTimer');
			await wait(4650);
			mark('previewStart');
		});
	}
	const vite = await createServer({
		configFile: false,
		root,
		cacheDir: root + '/../cache',
		server: { host: '127.0.0.1', port: 0 },
	});
	try {
		await vite.listen();
		const addr = vite.httpServer!.address();
		if (!addr || typeof addr === 'string') throw Error('no port');
		await btn('Claude Code').click();
		await composer().fill('Build a bedtime app with a moon.');
		await btn('Send').click();
		await record(page, 'design', async () => {
			await expect(page.getByText(/Pick one and save/)).toBeVisible();
			await wait(400);
			mark('day');
			await wait(500);
			mark('theme');
			await page.emulateMedia({ colorScheme: 'dark' });
			await wait(1070);
			const side = await showSidebar(page);
			await click(side.getByRole('radio', { name: 'Artifacts' }), 'artifacts');
			await click(
				side.getByRole('list', { name: 'Artifacts' }).getByRole('button', { name: 'Mockups', exact: true }),
				'mockups',
			);
			await page.keyboard.press('Control+;');
			await wait(260);
			await page.keyboard.press('s');
			await wait(700);
			const view = page.getByRole('region', { name: 'Mockups', exact: true });
			const form = view.frameLocator('iframe');
			await wait(400);
			await click(form.getByRole('button', { name: 'Forest' }), 'forest');
			await wait(550);
			await click(form.getByRole('switch'), 'fx');
			await wait(740);
			await click(form.getByRole('button', { name: 'Save design' }), 'save');
			await expect(form.getByText(/Design saved/)).toBeVisible();
			await wait(1100);
			await type(composer(), 'Build my selection.', 'design');
			await click(btn('Send'), 'apply');
			await expect(page.getByText(/I built the/)).toBeVisible();
			expect(JSON.parse(readFileSync(out + 'state.json', 'utf8'))).toEqual({ design: 'Forest', fireflies: true });
			mark('built');
			await wait(2150);
			await click(btn('New Tab').last(), 'create');
			await click(page.getByRole('menuitem', { name: 'Browser', exact: true }), 'browser');
			const address = page.getByRole('textbox', { name: 'Host address' });
			await address.fill('');
			await type(address, 'http://localhost:' + addr.port, 'host');
			await click(btn('Go'), 'go');
			const frame = page.getByRole('tabpanel', { name: 'Browser' }).frameLocator('iframe');
			await expect(frame.getByRole('heading')).toHaveText('Good night, Leo');
			await expect(frame.locator('em')).toHaveCount(35);
			mark('live');
			await wait(400);
			await click(frame.getByRole('button'), 'play');
			await wait(2670);
			mark('played');
		});
	} finally {
		await vite.close();
	}
	await record(page, 'terminal', async () => {
		await click(btn('New Tab').last(), 'newTerm');
		await click(page.getByRole('menuitem', { name: 'Terminal', exact: true }), 'terminal');
		await shellPrompt(page);
		await terminalCommand(
			page,
			"unset NO_COLOR; export PS1='nightlight ❯ '; printf '\\033]0;Sleep timer tests\\007'; clear",
		);
		await wait(800);
		const input = page.locator('.terminal:visible textarea');
		await type(input, 'node --test --watch', 'tests');
		mark('run');
		await input.press('Enter');
		await wait(2500);
		mark('desktopEnd');
	});
	git('add', '.');
	git('commit', '-qm', 'Build the bedtime preview');
	const cell = await browser.newPage({
		baseURL,
		viewport: { width: 390, height: 780 },
		deviceScaleFactor: 2.5,
		isMobile: true,
		hasTouch: true,
		colorScheme: 'dark',
		reducedMotion: 'no-preference',
	});
	await openProject(cell, 'nightlight');
	await wait(400);
	await record(cell, 'phone', async () => {
		await wait(500);
		mark('phoneStart');
		await wait(1150);
		await click(btn('Projects'), 'projects');
		await wait(400);
		await click(cell.getByRole('button', { name: /Build a bedtime.* in nightlight/ }), 'chat');
		await wait(1600);
		await type(composer(), 'Half speed, please.', 'slow');
		await click(btn('Send'), 'sendSlow');
		await wait(3550);
		await click(btn('Sidebar'), 'sidebar');
		await wait(350);
		const panel = await showSidebar(cell);
		await click(panel.getByRole('radio', { name: 'Git', exact: true }), 'git');
		await wait(400);
		const changes = panel.getByRole('list', { name: 'Changes', exact: true });
		await click(changes.getByRole('button', { name: 'moon.js', exact: true }), 'diff');
		await wait(2800);
		await click(btn('Sidebar'), 'sidebar2');
		await wait(300);
		await click(btn('Stage All Changes'), 'stage');
		await type(panel.getByRole('textbox', { name: 'Commit message' }), 'Slow the moon for bedtime', 'commit');
		await click(btn('Commit'), 'commitNow');
		await wait(1700);
		expect(git('log', '-1', '--format=%s').toString().trim()).toBe('Slow the moon for bedtime');
		await wait(720);
		mark('end');
	});
	await cell.close();
});
