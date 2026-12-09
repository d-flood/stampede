import { readdirSync, readFileSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { expect, test } from 'vitest';

test('Markdown editor sources depend only on the package and npm', () => {
	const root = fileURLToPath(new URL('../src/lib/markdown-editor/', import.meta.url));
	for (const entry of readdirSync(root, { recursive: true, withFileTypes: true })) {
		if (!entry.isFile() || !/\.[cm]?[jt]sx?$/.test(entry.name)) continue;
		const file = resolve(entry.parentPath, entry.name);
		const { importedFiles } = ts.preProcessFile(readFileSync(file, 'utf8'), true, true);
		for (const { fileName: specifier } of importedFiles) {
			const label = `${relative(root, file)} imports ${specifier}`;
			expect(specifier.startsWith('#'), label).toBe(false);
			if (specifier.startsWith('.') || isAbsolute(specifier) || specifier.startsWith('file:')) {
				const path = relative(root, specifier.startsWith('file:') ? fileURLToPath(specifier) : resolve(dirname(file), specifier));
				expect(path === '..' || path.startsWith(`..${sep}`) || isAbsolute(path), label).toBe(false);
			}
		}
	}
});
