import { expect, test } from './fixtures.ts';
import { mkdirSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs';
import { openProject, pinned, showSidebar } from './shell.ts';

test.use({ reducedMotion: 'reduce' });

test.describe('Stampede Work', () => {
	test.use({ edition: 'work' });

	test('New document writes rich text to a Markdown file', async ({ page }, { project }) => {
		const folder = 'writing-' + project.name;
		const root = process.env.STAMPEDE_E2E_ROOT + '/projects/' + folder;
		mkdirSync(root);
		await openProject(page, folder);
		await page.getByRole('main').getByRole('button', { name: 'New document' }).click();
		const dialog = page.getByRole('dialog', { name: 'New document' });
		await dialog.getByRole('textbox').fill('Chapter');
		await dialog.getByRole('button', { name: 'Create', exact: true }).click();
		const editor = page.getByRole('tabpanel');
		await expect(editor.getByRole('radio', { name: 'Write' })).toBeChecked();
		const content = editor.locator('.cm-content');
		await content.focus();
		await page.keyboard.press('ControlOrMeta+b');
		await page.keyboard.type('N');
		await page.keyboard.press('Backspace');
		await expect(content).toHaveText('');
		await page.keyboard.type('North Quay');
		await page.keyboard.press('ControlOrMeta+b');
		await page.keyboard.type(' records');
		await page.keyboard.press('ControlOrMeta+Shift+ArrowLeft');
		await page.keyboard.press('ControlOrMeta+i');
		await expect(content).toHaveText('North Quay records');
		await expect(editor.getByRole('button', { name: 'Italic', exact: true })).toHaveAttribute('aria-pressed', 'true');
		await editor.getByRole('button', { name: 'Save', exact: true }).click();
		await expect.poll(() => readFileSync(root + '/Chapter.md', 'utf8')).toBe('**North Quay** *records*');
	});
});

test('Markdown opens with live formatting, keeps edits across modes and refreshes, saves, and remembers the mode', async ({ page }, { project }) => {
	const name = `markdown-${project.name}`;
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`;
	mkdirSync(root);
	const original = '# Notes\n\nA **bold** paragraph.\n\n- First\n- Second\n';
	const edited = `${original}\n## Unsaved\n\n\`\`\`ts\n${'const example = true; '.repeat(40)}\n\`\`\`\n\n| Name | Value |\n| --- | --- |\n| Test | 42 |\n\n<script>window.markdownExecuted = true</script>\n`;
	writeFileSync(`${root}/notes.MD`, original);
	writeFileSync(`${root}/prose.markdown`, '# Prose\n');
	writeFileSync(`${root}/plain.txt`, 'Plain text');
	await openProject(page, name);
	let sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'notes.MD', exact: true }).click();
	const editor = page.getByRole('tabpanel');
	const source = editor.locator('.cm-content');
	const preview = editor.getByRole('region', { name: 'Markdown preview' });
	const sourceButton = editor.getByRole('radio', { name: 'Source', exact: true });
	const liveButton = editor.getByRole('radio', { name: 'Markdown', exact: true });
	const previewButton = editor.getByRole('radio', { name: 'Preview', exact: true });
	await expect(editor.getByRole('radiogroup', { name: 'View' }).getByRole('radio')).toHaveText(['Write', 'Markdown', 'Source', 'Preview']);
	await expect(liveButton).toBeChecked();
	await expect(source).toBeVisible();
	const paragraph = source.locator('.cm-line').nth(2);
	await expect(paragraph).toHaveText('A bold paragraph.');
	await expect(source.locator('.cm-line').nth(4)).toHaveText('•First');
	await paragraph.getByText('paragraph').click();
	await expect(paragraph).toHaveText('A **bold** paragraph.');
	await expect(source.locator('.cm-line').first()).toHaveText('Notes');
	await page.keyboard.press('ControlOrMeta+a');
	await page.keyboard.insertText(edited);
	await previewButton.click();
	await expect(previewButton).toBeChecked();
	await expect(source).toBeHidden();
	await expect(preview.getByRole('heading', { name: 'Notes', exact: true })).toBeVisible();
	await expect(preview.locator('strong')).toHaveText('bold');
	await expect(preview.getByRole('listitem')).toHaveCount(2);
	await expect(preview.getByRole('heading', { name: 'Unsaved' })).toBeVisible();
	await expect(preview.locator('pre code')).toContainText('const example = true;');
	const keyword = preview.locator('pre code span').first();
	await expect(keyword).toHaveText('const');
	await expect.poll(() => keyword.evaluate((span) => getComputedStyle(span).color !== getComputedStyle(span.parentElement!).color)).toBe(true);
	await expect(preview.getByRole('cell', { name: '42', exact: true })).toBeVisible();
	expect(readFileSync(`${root}/notes.MD`, 'utf8')).toBe(original);
	expect(await page.evaluate(() => 'markdownExecuted' in window)).toBe(false);
	await expect.poll(() => editor.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
	await sourceButton.click();
	await expect(source).toContainText('## Unsaved');
	await liveButton.click();
	await expect(editor.locator('.cm-lp-table')).toContainText('42');
	await expect(source).not.toContainText('## Unsaved');
	await expect(source).toContainText('Unsaved');
	await source.focus();
	await page.keyboard.press('ControlOrMeta+z');
	await expect(source).not.toContainText('Unsaved');
	await previewButton.click();
	await expect(preview.getByRole('heading', { name: 'Unsaved' })).toHaveCount(0);
	writeFileSync(`${root}/notes.MD`, '# Updated on disk\n');
	await expect(preview.getByRole('heading', { name: 'Updated on disk' })).toBeVisible();
	await sourceButton.click();
	await source.focus();
	await page.keyboard.press('ControlOrMeta+a');
	await page.keyboard.insertText('# Saved from preview\n');
	await previewButton.click();
	await editor.getByRole('button', { name: 'Save', exact: true }).click();
	await expect.poll(() => readFileSync(`${root}/notes.MD`, 'utf8')).toBe('# Saved from preview\n');
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'prose.markdown', exact: true }).click();
	await expect(previewButton).toBeChecked();
	await expect(preview.getByRole('heading', { name: 'Prose' })).toBeVisible();
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'plain.txt', exact: true }).click();
	await expect(previewButton).toHaveCount(0);
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'notes.MD', exact: true }).click();
	await expect(previewButton).toBeChecked();
	await expect(preview.getByRole('heading', { name: 'Saved from preview' })).toBeVisible();
	await sourceButton.click();
	await expect(source).toContainText('# Saved from preview');
	await page.reload();
	await expect(sourceButton).toBeChecked();
	await expect(source).toContainText('# Saved from preview');
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'prose.markdown', exact: true }).click();
	await expect(sourceButton).toBeChecked();
	await expect(source).toContainText('# Prose');
});

test('HTML previews render edits and disk changes in a sandbox', { tag: '@desktop' }, async ({ page }, { project }) => {
	const name = `html-${project.name}`;
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`;
	mkdirSync(root);
	const mockup = (heading: string) => `<!doctype html><html><head><title>Mockup</title></head><body><h1>${heading}</h1><div style="height:3000px"></div><script>document.body.dataset.ran = 'yes'; window.parent.document.body.dataset.escaped = 'yes'</script></body></html>`;
	writeFileSync(`${root}/mockup.html`, mockup('First'));
	let releaseGit!: () => void;
	const gitReady = new Promise<void>((resolve) => (releaseGit = resolve));
	await page.route('**/api/projects/*/git', async (route) => {
		await gitReady;
		await route.continue();
	});
	await openProject(page, name);
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'mockup.html', exact: true }).click();
	const editor = page.getByRole('tabpanel');
	const source = editor.locator('.cm-content');
	const editButton = editor.getByRole('radio', { name: 'Edit', exact: true });
	const previewButton = editor.getByRole('radio', { name: 'Preview', exact: true });
	const frame = editor.getByRole('region', { name: 'HTML preview' }).locator('iframe');
	const content = frame.contentFrame();
	await expect(source).toBeVisible();
	releaseGit();
	await expect(previewButton).toBeChecked();
	await expect(source).toBeHidden();
	await expect(frame).toHaveAttribute('sandbox', 'allow-scripts');
	await expect(content.getByRole('heading', { name: 'First' })).toBeVisible();
	await expect(content.locator('body')).toHaveAttribute('data-ran', 'yes');
	expect(await page.evaluate(() => document.body.dataset.escaped)).toBeUndefined();
	await content.locator('html').evaluate(() => scrollTo(0, 1200));
	writeFileSync(`${root}/mockup.html`, mockup('Second'));
	await expect(content.getByRole('heading', { name: 'Second' })).toBeAttached();
	await expect.poll(() => content.locator('html').evaluate(() => scrollY)).toBe(1200);
	await editButton.click();
	await source.focus();
	await page.keyboard.press('ControlOrMeta+a');
	await page.keyboard.insertText(mockup('Unsaved'));
	await previewButton.click();
	await expect(content.getByRole('heading', { name: 'Unsaved' })).toBeVisible();
	expect(readFileSync(`${root}/mockup.html`, 'utf8')).toBe(mockup('Second'));
});

test('multiline selections keep editor text visible', { tag: '@desktop' }, async ({ page }) => {
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/selection`;
	mkdirSync(root);
	writeFileSync(`${root}/selection.txt`, 'Selected text must remain visible.\nAcross multiple lines.\nIncluding this final line.\n');
	await openProject(page, 'selection');
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'selection.txt', exact: true }).click();
	const editor = page.locator('.editor:not([hidden])');
	const line = editor.locator('.cm-line').first();
	const foreground = await line.evaluate((element) => getComputedStyle(element).color);
	const paintedText = async () => {
		const screenshot = await line.screenshot();
		return page.evaluate(async ({ png, foreground }) => {
			const image = new Image();
			image.src = `data:image/png;base64,${png}`;
			await image.decode();
			const canvas = document.createElement('canvas');
			canvas.width = image.width;
			canvas.height = image.height;
			const context = canvas.getContext('2d')!;
			context.drawImage(image, 0, 0);
			const pixels = context.getImageData(0, 0, image.width, image.height).data;
			const rgb = foreground.match(/[\d.]+/g)!.slice(0, 3).map(Number);
			let count = 0;
			for (let offset = 0; offset < pixels.length; offset += 4) {
				if (rgb.every((value, channel) => Math.abs(pixels[offset + channel] - value) < 20)) count++;
			}
			return count;
		}, { png: screenshot.toString('base64'), foreground });
	};
	const unselected = await paintedText();
	expect(unselected).toBeGreaterThan(20);
	await editor.locator('.cm-content').focus();
	await page.keyboard.press('ControlOrMeta+a');
	await expect(editor.locator('.cm-selectionBackground')).not.toHaveCount(0);
	await expect.poll(paintedText).toBeGreaterThan(unselected * 0.7);
	await expect.poll(paintedText).toBeLessThan(unselected * 1.3);
});

test('line wrapping defaults to Markdown and toggles per editor without losing edits', { tag: '@desktop' }, async ({ page }) => {
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/wrapping`;
	const content = 'A long line of prose that should wrap inside the editor. '.repeat(80);
	mkdirSync(root);
	for (const file of ['notes.MD', 'prose.markdown', 'plain.txt', 'narrow.ts']) writeFileSync(`${root}/${file}`, content);
	await openProject(page, 'wrapping');
	let sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'notes.MD', exact: true }).click();
	const editor = page.locator('.editor:not([hidden])');
	const toggle = editor.getByRole('button', { name: 'Line wrapping', exact: true });
	const line = editor.locator('.cm-line').first();
	const wrapped = () => line.evaluate((element) => {
		const height = element.getBoundingClientRect().height;
		const lineHeight = parseFloat(getComputedStyle(element).lineHeight);
		return height > lineHeight * 2;
	});
	await expect(toggle).toHaveAttribute('aria-pressed', 'true');
	await expect.poll(wrapped).toBe(true);
	await toggle.click();
	await expect(toggle).toHaveAttribute('aria-pressed', 'false');
	await expect.poll(wrapped).toBe(false);
	await editor.locator('.cm-content').focus();
	await page.keyboard.press('ControlOrMeta+End');
	await page.keyboard.type(' unsaved edit');
	await toggle.click();
	await expect.poll(wrapped).toBe(true);
	await expect(editor.locator('.cm-content')).toContainText('unsaved edit');
	await editor.locator('.cm-content').focus();
	await page.keyboard.press('ControlOrMeta+z');
	await expect(editor.locator('.cm-content')).not.toContainText('unsaved edit');
	await toggle.click();
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'plain.txt', exact: true }).click();
	await expect(toggle).toHaveAttribute('aria-pressed', 'false');
	await expect.poll(wrapped).toBe(false);
	await toggle.click();
	await expect.poll(wrapped).toBe(true);
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'notes.MD', exact: true }).click();
	await expect(toggle).toHaveAttribute('aria-pressed', 'false');
	await expect.poll(wrapped).toBe(false);
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'prose.markdown', exact: true }).click();
	await expect(toggle).toHaveAttribute('aria-pressed', 'true');
	await expect.poll(wrapped).toBe(true);
	sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'narrow.ts', exact: true }).click();
	await sidebar.getByRole('button', { name: 'Sidebar' }).click();
	await expect(toggle).toHaveAttribute('aria-pressed', 'false');
	await expect.poll(wrapped).toBe(false);
	await page.keyboard.press('Control+;');
	await page.keyboard.press('s');
	await expect(page.getByRole('tablist', { name: 'Right Tabs' }).getByRole('tab', { name: 'narrow.ts', exact: true })).toBeVisible();
	const right = page.locator('.editor:not([hidden])').filter({ hasText: 'narrow.ts' });
	const rightToggle = right.getByRole('button', { name: 'Line wrapping', exact: true });
	const rightWrapped = () => right.locator('.cm-line').first().evaluate((element) => {
		const height = element.getBoundingClientRect().height;
		const lineHeight = parseFloat(getComputedStyle(element).lineHeight);
		return height > lineHeight * 2;
	});
	await expect(rightToggle).toHaveAttribute('aria-pressed', 'true');
	await expect.poll(rightWrapped).toBe(true);
	await rightToggle.click();
	await expect(rightToggle).toHaveAttribute('aria-pressed', 'false');
	await expect.poll(rightWrapped).toBe(false);
});

test('Editor markers and Agent file changes preserve explicit edits', async ({ page }, { project }) => {
	const file = `${project.name}.txt`;
	await openProject(page, 'alpha');
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: file, exact: true }).click();

	const line = page.locator('.cm-line', { hasText: 'two' });
	await line.click();
	await page.keyboard.press('End');
	await page.keyboard.type(' edited');
	const tab = await pinned(page.getByRole('tablist', { name: 'Tabs' }).getByRole('tab', { name: file }));
	await expect(tab.getByTitle('Unsaved changes')).toBeVisible();
	if (project.name === 'desktop') await page.keyboard.press('ControlOrMeta+s');
	else await page.getByRole('button', { name: 'Save', exact: true }).click();
	await expect(tab.getByTitle('Unsaved changes')).toHaveCount(0);

	const marker = page.locator('.cm-changeGutter .cm-change-modified');
	await expect(marker).toHaveCount(1);
	await expect
		.poll(async () => {
			const [mark, text] = await Promise.all([marker.boundingBox(), line.boundingBox()]);
			return mark && text && Math.abs(mark.y + mark.height / 2 - (text.y + text.height / 2));
		})
		.toBeLessThan(2);

	const files = await showSidebar(page);
	await files.getByRole('button', { name: `empty-${project.name}.ts`, exact: true }).click();
	await page.locator('.editor:not([hidden]) .cm-content').click();
	await page.keyboard.type('export const added = true;');
	await expect(page.locator('.editor:not([hidden]) .cm-changeGutter .cm-gutterElement[class*="cm-change-"]')).toHaveCount(1);

	const tree = await showSidebar(page);
	await tree.getByRole('button', { name: 'Show ignored files' }).click();
	await tree.getByRole('button', { name: 'ignored', exact: true }).click();
	await tree.getByTitle(`ignored/${project.name}.txt`, { exact: true }).click();
	const current = page.locator('.editor:not([hidden])');
	await expect(current.locator('.cm-content')).toContainText('initial ignored contents');
	const ignored = `${process.env.STAMPEDE_E2E_ROOT}/projects/alpha/ignored/${project.name}.txt`;
	writeFileSync(ignored, 'changed by Agent\n');
	await expect(current.locator('.cm-content')).toContainText('changed by Agent');
	await current.locator('.cm-content').click();
	await page.keyboard.press('End');
	await page.keyboard.type(' with unsaved edits');
	writeFileSync(ignored, 'changed again by Agent\n');
	await expect(current.getByRole('button', { name: 'Keep mine' })).toBeVisible();
	await current.getByRole('button', { name: 'Keep mine' }).click();
	await expect(current.locator('.cm-content')).toContainText('with unsaved edits');
	unlinkSync(ignored);
	await expect(current.getByRole('button', { name: 'Keep mine' })).toBeVisible();
	await current.getByRole('button', { name: 'Keep mine' }).click();
	if (project.name === 'desktop') {
		await current.locator('.cm-content').click();
		await page.keyboard.press('ControlOrMeta+s');
	}
	else await current.getByRole('button', { name: 'Save', exact: true }).click();
	await expect.poll(() => {
		try { return readFileSync(ignored, 'utf8'); } catch { return ''; }
	}).toContain('with unsaved edits');
});

test('inactive Editor Tabs keep Undo history and track deleted files after reopening', { tag: '@desktop' }, async ({ page }) => {
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/edits`;
	mkdirSync(root);
	for (let i = 0; i < 5; i++) writeFileSync(`${root}/file${i}.txt`, `original ${i}`);
	await openProject(page, 'edits');
	const sidebar = await showSidebar(page);
	const doc = page.locator('.editor:visible .cm-content');
	async function visit(index: number) {
		await sidebar.getByRole('button', { name: `file${index}.txt`, exact: true }).click();
		await expect(doc).toContainText(`original ${index}`);
	}
	await visit(0);
	await doc.click();
	await page.keyboard.press('ControlOrMeta+End');
	await page.keyboard.type(' changed');
	await page.keyboard.press('ControlOrMeta+s');
	await expect.poll(() => readFileSync(`${root}/file0.txt`, 'utf8')).toContain('changed');
	for (let i = 1; i < 5; i++) await visit(i);
	await visit(0);
	await doc.click();
	await page.keyboard.press('ControlOrMeta+z');
	await expect(doc).toHaveText('original 0');
	await page.keyboard.press('ControlOrMeta+s');
	await expect.poll(() => readFileSync(`${root}/file0.txt`, 'utf8')).toBe('original 0');
	await visit(1);
	await visit(2);
	await visit(0);
	await doc.press(process.platform === 'darwin' ? 'Meta+Shift+z' : 'Control+y');
	await expect(doc).toHaveText('original 0 changed');
	await doc.press('ControlOrMeta+z');
	await expect(doc).toHaveText('original 0');
	await expect.poll(() => page.evaluate(async () => {
		const layout = await (await fetch(`/api/devices/${sessionStorage.getItem('deviceId')}/layout`)).json();
		const project = layout?.projects[layout.focusedProject];
		return [project?.tabs.length, project?.active?.path];
	})).toEqual([5, 'file0.txt']);
	await page.route('**/api/devices/*/layout', (route) => route.abort('connectionreset'), { times: 1 });
	await page.reload();
	await expect(doc).toHaveText('original 0');
	unlinkSync(`${root}/file1.txt`);
	await expect(page.getByRole('tab', { name: 'file1.txt' })).toHaveClass(/deleted/);
});

test('find panel searches, steps, replaces and closes, and Ctrl+Shift+K still deletes a line', { tag: '@desktop' }, async ({ page }, { project }) => {
	const name = `find-${project.name}`;
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/${name}`;
	mkdirSync(root);
	writeFileSync(`${root}/code.ts`, 'const alpha = 1;\nconst Alpha = alpha + 1;\n');
	await openProject(page, name);
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'code.ts', exact: true }).click();
	const editor = page.getByRole('tabpanel');
	const source = editor.locator('.cm-content');
	await source.click();
	await page.keyboard.press('ControlOrMeta+f');
	const panel = editor.getByRole('search');
	const find = panel.getByRole('textbox', { name: 'Find', exact: true });
	await expect(find).toBeFocused();
	await find.fill('alpha');
	await expect(editor.locator('.cm-searchMatch')).toHaveCount(3);
	await panel.getByRole('button', { name: 'Match case' }).click();
	await expect(editor.locator('.cm-searchMatch')).toHaveCount(2);
	await find.press('Enter');
	await expect(editor.locator('.cm-searchMatch-selected')).toHaveCount(1);
	await panel.getByRole('textbox', { name: 'Replace', exact: true }).fill('beta');
	await panel.getByRole('button', { name: 'Replace all' }).click();
	await expect(source).toHaveText(/const beta = 1;\s*const Alpha = beta \+ 1;/);
	await source.click();
	await page.keyboard.press('ControlOrMeta+f');
	await expect(find).toBeFocused();
	await page.keyboard.press('Escape');
	await expect(panel).toBeHidden();
	await page.keyboard.press('ControlOrMeta+Shift+K');
	await expect(editor.locator('.cm-line')).toHaveCount(2);
});

test('Preview prints only the document, in a document theme remembered across reloads', { tag: '@desktop' }, async ({ page }) => {
	const root = `${process.env.STAMPEDE_E2E_ROOT}/projects/printing`;
	mkdirSync(root);
	writeFileSync(`${root}/letter.md`, '# Letter\n\nDear reader.\n');
	await openProject(page, 'printing');
	const sidebar = await showSidebar(page);
	await sidebar.getByRole('button', { name: 'letter.md', exact: true }).click();
	const editor = page.getByRole('tabpanel');
	await editor.getByRole('radio', { name: 'Preview', exact: true }).click();
	await editor.getByRole('button', { name: 'Document theme: Plain' }).click();
	await page.getByRole('menuitemcheckbox', { name: 'Book' }).click();
	await expect(editor.getByRole('button', { name: 'Document theme: Book' })).toBeVisible();
	await expect.poll(() => page.evaluate(async () => {
		const layout = await (await fetch(`/api/devices/${sessionStorage.getItem('deviceId')}/layout`)).json();
		return layout?.documentTheme;
	})).toBe('book');
	await page.reload();
	const document = editor.getByRole('region', { name: 'Markdown preview' }).getByRole('article');
	await expect(document).toHaveAttribute('data-document-theme', 'book');
	const tabs = page.getByRole('tablist', { name: 'Tabs', exact: true });
	await expect(tabs).toBeVisible();
	await page.emulateMedia({ media: 'print' });
	await expect(document).toBeVisible();
	await expect(tabs).toBeHidden();
});
