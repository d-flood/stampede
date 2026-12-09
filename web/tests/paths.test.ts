import { basename, dirname, fileUri, fromFileUri, isAbsolute, join, projectRelative, relative, shortenHome, type HostPath } from '#lib/paths.ts';
import { expect, test } from 'vitest';

const windows: HostPath = { os: 'windows', home: 'C:\\Users\\me' };
const linux: HostPath = { os: 'linux', home: '/home/me' };

test.each([
	{
		host: windows, root: 'C:\\Users\\me', path: 'c:/users/ME\\repo/a b.ts',
		name: 'a b.ts', parent: 'c:\\users\\ME\\repo', joined: 'C:\\Users\\me\\repo\\a b.ts',
		below: 'repo/a b.ts', short: '~\\repo\\a b.ts', uri: 'file:///c:/users/ME/repo/a%20b.ts'
	},
	{
		host: windows, root: '\\\\server\\share', path: '\\\\server/share\\repo/a b.ts',
		name: 'a b.ts', parent: '\\\\server\\share\\repo', joined: '\\\\server\\share\\repo\\a b.ts',
		below: 'repo/a b.ts', short: '\\\\server/share\\repo/a b.ts', uri: 'file://server/share/repo/a%20b.ts'
	},
	{
		host: linux, root: '/home/me', path: '/home/me/repo/c#/a b?.ts',
		name: 'a b?.ts', parent: '/home/me/repo/c#', joined: '/home/me/repo/c#/a b?.ts',
		below: 'repo/c#/a b?.ts', short: '~/repo/c#/a b?.ts', uri: 'file:///home/me/repo/c%23/a%20b%3F.ts'
	}
])('Host paths: $path', ({ host, root, path, name, parent, joined, below, short, uri }) => {
	expect(isAbsolute(path, host)).toBe(true);
	expect(basename(path, host)).toBe(name);
	expect(dirname(path, host)).toBe(parent);
	expect(join(host, root, below)).toBe(joined);
	expect(relative(root, path, host)).toBe(below);
	expect(shortenHome(path, host)).toBe(short);
	expect(fileUri(path, host)).toBe(uri);
	expect(projectRelative(root, fromFileUri(decodeURIComponent(uri), host), host)).toBe(below);
	expect(relative(root, root + '-other/a.ts', host)).toBeUndefined();
	expect(relative(root, path.replace('repo', '..'), host)).toBeUndefined();
	expect(isAbsolute('repo/a.ts', host)).toBe(false);
});

test.each([
	[windows, 'C:\\', 'C:\\'],
	[windows, 'C:/', 'C:\\'],
	[windows, '\\\\server\\share', '\\\\server\\share'],
	[linux, '/', '/']
] as const)('absolute roots: %s %s', (host, path, parent) => {
	expect(isAbsolute(path, host)).toBe(true);
	expect(dirname(path, host)).toBe(parent);
	expect(relative(path, join(host, path, 'file'), host)).toBe('file');
});

test('home shortening uses the supplied home and respects its boundary', () => {
	expect(shortenHome('C:/USERS/me', windows)).toBe('~');
	expect(shortenHome('C:\\Users\\me2\\repo', windows)).toBe('C:\\Users\\me2\\repo');
	expect(shortenHome('/home/other/repo', linux)).toBe('/home/other/repo');
	expect(isAbsolute('C:relative', windows)).toBe(false);
	expect(isAbsolute('C:\\Users\\me', linux)).toBe(false);
	expect(relative('/home/Me', '/home/me/a.ts', linux)).toBeUndefined();
});
