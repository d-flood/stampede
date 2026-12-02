import { expect, test as base } from '../tests/browser.ts';
import { execFileSync, spawn } from 'node:child_process';
import { closeSync, cpSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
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

export const test = base.extend<{ starterRigs: boolean }, { projectTemplate: string }>({
	starterRigs: [false, { option: true }],
	projectTemplate: [async ({}, use) => {
		const template = mkdtempSync(join(process.env.STAMPEDE_E2E_ROOT!, 'template-'));
		try {
			execFileSync(python, [fixtures, template]);
			if (windowsHost) {
				const bin = join(template, 'fake-bin');
				mkdirSync(bin);
				const launcher = join(dirname(process.env.STAMPEDE_E2E_BINARY!), 'examples/fake_agent.exe');
				for (const name of ['claude', 'codex', 'copilot', 'agy', 'gh', 'schtasks', 'tailscale']) {
					cpSync(launcher, join(bin, name + '.exe'));
				}
			}
			await use(template);
		} finally {
			rmSync(template, { recursive: true, force: true });
		}
	}, { scope: 'worker' }],
	baseURL: async ({ starterRigs, projectTemplate }, use, testInfo) => {
		const parent = process.env.STAMPEDE_E2E_ROOT!;
		const root = mkdtempSync(join(parent, 'test-'));
		try {
			cpSync(projectTemplate, root, { recursive: true });
			for (const file of ['config.toml', 'codex-threads.json']) {
				writeFileSync(join(root, file), readFileSync(join(root, file), 'utf8').replaceAll(JSON.stringify(projectTemplate).slice(1, -1), JSON.stringify(root).slice(1, -1)));
			}
			const port = String(await unusedPort());
			if (starterRigs) writeFileSync(join(root, 'config.toml'), `roots = [${JSON.stringify(join(root, 'projects'))}]\n`);
			process.env.STAMPEDE_E2E_ROOT = root;
			const log = testInfo.outputPath('server.log');
			mkdirSync(dirname(log), { recursive: true });
			const output = openSync(log, 'w');
			const server = spawn(process.env.STAMPEDE_E2E_BINARY!, [
				'serve', '--port', port, '--data-dir', join(root, 'data'), '--config', join(root, 'config.toml')
			], { env: {
				...process.env,
				CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING: undefined,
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
				if (server.exitCode !== null) throw new Error(`Test server exited: ${server.exitCode}; see ${log}`);
				try { return (await fetch(`${url}/api/version`)).ok; }
				catch { return false; }
			}, { timeout: 10_000, intervals: [25, 50, 100] }).toBe(true);
			await use(url);
		} finally {
			process.env.STAMPEDE_E2E_ROOT = parent;
			execFileSync(python, [cleanup, root]);
			try {
				rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
			} catch (error) {
				if (!windowsHost) throw error;
				execFileSync(python, [cleanup, root]);
				rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
			}
		}
	}
});
