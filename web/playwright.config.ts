import { defineConfig, devices } from '@playwright/test';
import { browserLaunchOptions } from './e2e/gpu.ts';

if (!process.env.STAMPEDE_E2E_ROOT || !process.env.STAMPEDE_E2E_BINARY) {
	throw new Error('Run Playwright through ./check e2e');
}

const desktop = { ...devices['Desktop Chrome'], viewport: { width: 1280, height: 800 } };
const pixel = { ...devices['Pixel 8 Pro'], viewport: { width: 448, height: 998 } };
const excluded = process.platform === 'win32' ? '@unix' : '@windows';
const performance = process.env.STAMPEDE_CHECK_PERF === '1';

export default defineConfig({
	testDir: 'e2e',
	fullyParallel: !performance,
	workers: performance ? 1 : 3,
	retries: process.env.CI && !performance ? 1 : 0,
	failOnFlakyTests: !!process.env.CI,
	// The parallel browsers saturate Windows runners, stalling process launches for seconds.
	expect: { timeout: process.platform === 'win32' ? 10_000 : 5_000 },
	reporter: [['dot'], ['json', { outputFile: performance ? '../target/check/e2e-perf-results.json' : '../target/check/e2e-results.json' }]],
	use: { launchOptions: browserLaunchOptions, reducedMotion: 'reduce' },
	projects: performance ? [
		{ name: 'desktop-perf', testMatch: 'perf.spec.ts', use: desktop }
	] : [
		{ name: 'desktop', grepInvert: new RegExp(`@phone|${excluded}`), testIgnore: 'perf.spec.ts', use: desktop },
		{ name: 'pixel', grepInvert: new RegExp(`@desktop|${excluded}`), testIgnore: 'perf.spec.ts', use: pixel }
	]
});
