import { supports } from '#lib/host-features.ts';
import { expect, test } from 'vitest';

test('Windows Hosts lack the deferred features', () => {
	for (const feature of ['cloud-hosts', 'language-servers', 'desktop'] as const) {
		expect(supports({ os: 'windows', home: '' }, feature)).toBe(false);
		expect(supports({ os: 'linux', home: '' }, feature)).toBe(true);
		expect(supports({ os: 'macos', home: '' }, feature)).toBe(true);
	}
});
