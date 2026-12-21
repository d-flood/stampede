import { brief } from '#lib/chat/brief.ts';
import { count } from '#lib/chat/count.ts';
import { formatCommand } from '#lib/chat/format-command.ts';
import { commands, unmatchedRunning, waits } from '#lib/chat/shells.ts';
import type { Item } from '#lib/device.svelte.ts';
import { expect, test } from 'vitest';

test('token labels keep the thousand and million boundaries readable', () => {
	expect([999, 1000, 999_499, 999_500, 1_050_000].map(count)).toEqual(['999', '1k', '999k', '1M', '1.1M']);
});

test('command summaries shorten private home paths and preserve command arguments', () => {
	expect(brief('cat /home/alice/project/notes.txt', { os: 'linux', home: '/home/alice' })).toBe('cat ~/project/notes.txt');
	expect(brief('cat /Users/alice/project/notes.txt', { os: 'macos', home: '/Users/alice' })).toBe('cat ~/project/notes.txt');
	expect(brief('printf "hello world"', { os: 'linux', home: '/home/alice' })).toBe('printf "hello world"');
	expect(brief('git commit -m "fix a/b/c and d/e/f/g"', { os: 'linux', home: '/home/alice' })).toBe('git commit -m "fix a/b/c and d/e/f/g"');
	expect(brief('sh -c "cat /home/alice/project/notes.txt"', { os: 'linux', home: '/home/alice' })).toBe('sh -c "cat ~/project/notes.txt"');
	const windows = { os: 'windows', home: 'C:\\Users\\alice' } as const;
	expect(brief('curl https://api.github.com/repos/foo/bar/issues/123', windows)).toBe('curl https://…/issues/123');
	expect(brief('type "C:\\Users\\Al Ice\\My Docs\\a.txt"', { ...windows, home: 'C:\\Users\\Al Ice' })).toBe('type "~\\My Docs\\a.txt"');
});

test('running-shell sources retain nested ownership and stable item paths', () => {
	const command: Item = { kind: 'command', command: 'pnpm dev', status: 'running', output: '' };
	const items: Item[] = [{ kind: 'text', text: 'Working', streaming: false, phase: 'commentary' }, command,
		{ kind: 'subagent', id: 'child', name: 'Builder', task: 'Build', status: 'done', items: [command] }];
	const listed = commands(items);
	expect(listed).toEqual([{ id: '/1', owner: 'Main', item: command }, { id: '/2/0', owner: 'Builder', item: command }]);
	expect(unmatchedRunning(listed, [
		{ kind: 'command', label: 'pnpm dev' },
		{ kind: 'command', label: 'pnpm dev' },
		{ kind: 'command', label: 'cargo test' },
		{ kind: 'command', label: 'until gh run view 1; do…' },
		{ kind: 'subagent', label: 'Build' }
	], ['Running until gh run view 1; do\n\tsleep 30\ndone', 'Running cargo test'])).toEqual([{ id: 'running/cargo test#0', owner: 'Subagent', item: { kind: 'command', command: 'cargo test', status: 'running', output: '' } }]);
});

test('only commands that begin by sleeping or polling count as waits', () => {
	for (const command of [
		`S=~/scratch; timeout 580 bash -c "until grep -q 'passed\\|failed' $S/run.txt; do sleep 3; done"; tail -60 $S/run.txt`,
		`cd ~/app && T=$(dirname "$S")\nfor i in $(seq 1 118); do rg -q 'all-done' $T/log && break; sleep 5; done; cat $T/log`,
		'while pgrep -f check_run; do\n  sleep 10\ndone',
		'sleep 60; gh run view 42'
	]) expect(waits(`Running ${command}`), command).toBe(true);
	for (const activity of [
		null,
		'Thinking…',
		'Running pnpm build && until curl -s localhost; do sleep 1; done',
		'Running sleep 2; ./check components',
		'Running for spec in a b; do ./check e2e $spec; done',
		`Running cat > wait.sh <<'E'\nuntil test -f ready; do sleep 5; done\nE`
	]) expect(waits(activity), String(activity)).toBe(false);
});

test('command formatting breaks shell operators while preserving arguments and uncertain syntax', () => {
	const cases = [
		['cd web && rg -n \'a|b; c && d\' src | sort || echo "failed"; pwd', 'cd web &&\n  rg -n \'a|b; c && d\' src |\n  sort ||\n  echo "failed";\npwd'],
		['build 2>&1 |& tee build.log & echo started', 'build 2>&1 |&\n  tee build.log &\necho started'],
		['printf a\\|b | cat >|result', 'printf a\\|b |\n  cat >|result'],
		['echo "$HOME" && echo done', 'echo "$HOME" &&\n  echo done'],
		['python3 -c \'print("a;b|c")\' | head', 'python3 -c \'print("a;b|c")\' |\n  head']
	];
	for (const [command, expected] of cases) expect(formatCommand(command)).toBe(expected);
	for (const command of [
		'pnpm -C web check',
		'echo "unfinished | cat',
		'echo a | cat \\',
		'echo a # comment | cat',
		'cat <<EOF | sort\na|b\nEOF',
		'cat <<EOF | sort',
		'if true; then echo yes; fi',
		'[[ a || b ]] && echo yes',
		'echo $(printf "a|b") | cat',
		'echo "$(printf "a|b")" | cat',
		'echo ${value:-a|b} | cat',
		'echo `printf a` | cat',
		"printf $'a\\\'|b' | cat",
		'(echo a; echo b) | cat'
	]) expect(formatCommand(command)).toBe(command);
});
