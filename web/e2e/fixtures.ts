import { expect, test as base } from '../tests/browser.ts';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { closeSync, cpSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { delimiter, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

export { expect } from '@playwright/test';

const repository = fileURLToPath(new URL('../../', import.meta.url));
const fixtures = join(repository, 'scripts/check_fixtures.py');
const cleanup = join(repository, 'scripts/check_cleanup.py');
const fakes = join(repository, 'crates/stampede/tests/fake');
export const windowsHost = process.platform === 'win32';
const python = windowsHost ? 'python' : 'python3';
const shell = join(repository, 'web/e2e/bash');
const pendingRemoval = new Set<string>();

async function removeRoot(root: string) {
	try {
		await rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
		pendingRemoval.delete(root);
	} catch (error) {
		if (!windowsHost || (error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
		pendingRemoval.add(root);
	}
}

async function unusedPort() {
	const server = createServer();
	await new Promise<void>((resolve, reject) => {
		server.once('error', reject);
		server.listen(0, '127.0.0.1', resolve);
	});
	const address = server.address();
	await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
	if (!address || typeof address === 'string') throw new Error('Could not allocate a test port');
	return address.port;
}

export const test = base.extend<{ starterRigs: boolean; edition: 'stampede' | 'work' }, { projectTemplate: string }>({
	starterRigs: [false, { option: true }],
	edition: ['stampede', { option: true }],
	projectTemplate: [async ({}, use) => {
		const template = mkdtempSync(join(process.env.STAMPEDE_E2E_ROOT!, 'template-'));
		try {
			execFileSync(python, [fixtures, template]);
			if (windowsHost) {
				const bin = join(template, 'fake-bin');
				mkdirSync(bin);
				const launcher = join(dirname(process.env.STAMPEDE_E2E_BINARY!), 'examples/fake_agent.exe');
				for (const name of ['claude', 'codex', 'copilot', 'agy', 'opencode', 'gh', 'schtasks', 'tailscale']) {
					cpSync(launcher, join(bin, name + '.exe'));
				}
			}
			await use(template);
		} finally {
			rmSync(template, { recursive: true, force: true });
			await Promise.all([...pendingRemoval].map(async (root) => {
				await removeRoot(root);
				if (pendingRemoval.has(root)) console.warn(`Temporary directory remains locked: ${root}`);
			}));
		}
	}, { scope: 'worker', timeout: windowsHost ? 180_000 : undefined }],
	baseURL: [async ({ starterRigs, edition, projectTemplate }, use, testInfo) => {
		const parent = process.env.STAMPEDE_E2E_ROOT!;
		const root = mkdtempSync(join(parent, 'test-'));
		let server: ChildProcess | undefined;
		try {
			cpSync(projectTemplate, root, { recursive: true });
			for (const file of ['config.toml', 'codex-threads.json']) {
				writeFileSync(join(root, file), readFileSync(join(root, file), 'utf8').replaceAll(JSON.stringify(projectTemplate).slice(1, -1), JSON.stringify(root).slice(1, -1)));
			}
			const port = String(await unusedPort());
			if (starterRigs) writeFileSync(join(root, 'config.toml'), `roots = [${JSON.stringify(join(root, 'projects'))}]\n`);
			if (edition !== 'stampede') writeFileSync(join(root, 'config.toml'), `edition = ${JSON.stringify(edition)}\n${readFileSync(join(root, 'config.toml'), 'utf8')}`);
			process.env.STAMPEDE_E2E_ROOT = root;
			const log = testInfo.outputPath('server.log');
			mkdirSync(dirname(log), { recursive: true });
			const output = openSync(log, 'w');
			const running = server = spawn(process.env.STAMPEDE_E2E_BINARY!, [
				'serve', '--port', port, '--data-dir', join(root, 'data'), '--config', join(root, 'config.toml')
			], { env: {
				...process.env,
				CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING: undefined,
				...Object.fromEntries(['OPENCODE_CLI_PATH', 'OPENCODE_CONFIG', 'OPENCODE_CONFIG_DIR', 'OPENCODE_CONFIG_CONTENT', 'OPENCODE_DB', 'OPENCODE_PASSWORD', 'OPENCODE_SERVER_PASSWORD'].map((name) => [name, undefined])),
				SHELL: windowsHost ? undefined : process.env.STAMPEDE_E2E_SHELL ?? shell,
				CODEX_HOME: join(root, 'codex'),
				PATH: [windowsHost ? join(root, 'fake-bin') : fakes, process.env.PATH].join(delimiter),
				PYTHONUTF8: '1',
				...(windowsHost ? { STAMPEDE_TEST_ROOT: root } : {}),
				...(starterRigs ? { STAMPEDE_FAKE_FIXTURE: 'simple-turn', CLAUDE_CONFIG_DIR: join(root, 'claude') } : {})
			}, stdio: ['ignore', output, output] });
			closeSync(output);
			const url = `http://127.0.0.1:${port}`;
			await expect.poll(async () => {
				if (running.exitCode !== null) throw new Error(`Test server exited: ${running.exitCode}; see ${log}`);
				try { return (await fetch(`${url}/api/version`)).ok; }
				catch { return false; }
			}, { timeout: 10_000, intervals: [25, 50, 100] }).toBe(true);
			await use(url);
		} finally {
			process.env.STAMPEDE_E2E_ROOT = parent;
			execFileSync(python, [cleanup, root]);
			if (windowsHost && server?.exitCode === null && server.signalCode === null) server.kill();
			await removeRoot(root);
		}
	}, { scope: 'test', timeout: windowsHost ? 90_000 : undefined }]
});
