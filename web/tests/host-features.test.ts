import { supports } from '#lib/host-features.ts';
import type { HostInfo, Tool } from '#lib/paths.ts';
import { expect, test } from 'vitest';

const all: Tool[] = ['terminals', 'language-servers', 'dev-browser'];
const stampede = (os: HostInfo['os']): HostInfo => ({ os, home: '', edition: 'stampede', tools: all, local: false });
const work = (os: HostInfo['os']): HostInfo => ({ os, home: '', edition: 'work', tools: [], local: false });

test('Windows Hosts lack the deferred features and Work Hosts lack Host-level developer tools', () => {
	for (const feature of ['cloud-hosts', 'language-servers', 'desktop'] as const) {
		expect(supports(stampede('windows'), feature)).toBe(false);
		expect(supports(stampede('linux'), feature)).toBe(true);
		expect(supports(stampede('macos'), feature)).toBe(true);
	}
	for (const tool of all) {
		expect(supports(work('linux'), tool)).toBe(false);
		expect(supports(work('macos'), tool)).toBe(false);
		expect(supports(work('windows'), tool)).toBe(false);
	}
	expect(supports(stampede('windows'), 'terminals')).toBe(true);
	expect(supports(stampede('windows'), 'dev-browser')).toBe(true);
	expect(supports(work('linux'), 'cloud-hosts')).toBe(true);
	expect(supports(work('linux'), 'desktop')).toBe(true);
});
