import { hostOf, projectId as hostedId, projectUrl } from '#lib/host.ts';
import { json, RequestError } from '#lib/files.svelte.ts';
import type { Owner } from '#lib/owner.ts';

export type Kind = 'added' | 'modified' | 'deleted' | 'renamed' | 'untracked' | 'conflicted';

export type Change = { path: string; kind: Kind; from?: string; blob?: string };

export type Operation = 'merge' | 'rebase' | 'cherry-pick' | 'revert';

type LineCount = { added: number; deleted: number };

export type LineTotals = LineCount & { complete: boolean; byPath?: Record<string, LineCount> };

export type Git = {
	totals?: LineTotals;
	isRepo: boolean;
	isRoot: boolean;
	head?: string;
	branch?: string;
	detached?: boolean;
	upstream?: string;
	ahead: number;
	behind: number;
	origin?: boolean;
	operation?: Operation;
	changes: Change[];
	staged: Change[];
	unstaged: Change[];
	conflicted: Change[];
	submodules?: Submodule[];
};

/** A submodule checked out in the Project, its paths named from the Project's root. */
export type Submodule = Git & { path: string; moved?: boolean };

export type Trunk = { branch: string; behind: number };

export type ReleaseState = 'available' | 'queued' | 'waiting' | 'starting' | 'downloading' | 'verifying' | 'swapping' | 'restarting' | 'refused' | 'restored';

export type Update =
	| { kind: 'source'; behind: number; subjects: string[]; pulled: boolean; head: string }
	| {
			kind: 'release';
			version: string;
			entries: { version: string; notes: string[] }[];
			endsTerminals: boolean;
			state: ReleaseState;
			percent?: number;
			failure?: string;
			interrupts: { chatId: string; owner: Owner; title: string }[];
	  };

export type Stash = { message: string; date: string };

export type Refs = { local: string[]; remote: string[]; default?: string };

export type Comparison = { target: string; source: string; mergeBase: string; files: Change[]; totals?: LineTotals };

export type Commit = { sha: string; short: string; subject: string; author: string; date: string };

/** How far a commit has spread: onto the trunk, onto some remote, or nowhere beyond this repository. */
export type Reach = 'trunk' | 'pushed' | 'local';

/** A commit in History; `side` marks one the trunk has but the current branch lacks. */
export type Logged = Commit & { reach: Reach; side?: boolean; refs?: string[] };

export type Log = { commits: Logged[]; cursor?: string; trunk?: string; base?: string };

export type Merged = { kind: 'side'; commits: Commit[]; more: number } | { kind: 'sync'; count: number; onto: string; foldable: boolean };

export type Regroupee = Commit & { message: string; pushed: boolean; merge?: Merged };

export type Regroupable = { head: string; trunk?: string; commits: Regroupee[] };

export const kinds: { kind: Kind; letter: string; label: string }[] = [
	{ kind: 'modified', letter: 'M', label: 'Modified' },
	{ kind: 'renamed', letter: 'R', label: 'Renamed' },
	{ kind: 'added', letter: 'A', label: 'Added' },
	{ kind: 'untracked', letter: 'U', label: 'Untracked' },
	{ kind: 'deleted', letter: 'D', label: 'Deleted' },
	{ kind: 'conflicted', letter: '!', label: 'Conflicted' }
];

export const letters = Object.fromEntries(kinds.map(({ kind, letter }) => [kind, letter])) as Record<Kind, string>;

export async function status(projectId: string, signal: AbortSignal, count?: { repo?: string }): Promise<Git> {
	const query = count ? `?${new URLSearchParams({ totals: 'true', ...(count.repo && { repo: count.repo }) })}` : '';
	return json(await fetch(projectUrl(projectId, `git${query}`), { signal }));
}

/** The commit `path` was last committed against: its submodule's HEAD when one holds it. */
export function headOf(git: Git, path: string): string | undefined {
	return git.submodules?.find((submodule) => path.startsWith(`${submodule.path}/`))?.head ?? git.head;
}

/** A git route of the Project or, given `repo`, of the submodule checked out there. */
function scoped(action: string, repo?: string, query: Record<string, string> = {}): string {
	const params = new URLSearchParams(repo ? { ...query, repo } : query).toString();
	return `git/${action}${params ? `?${params}` : ''}`;
}

export function indexUrl(projectId: string, path: string): string {
	return projectUrl(projectId, `git/index?${new URLSearchParams({ path })}`);
}

export async function index(projectId: string, path: string): Promise<string> {
	return text(await fetch(indexUrl(projectId, path)));
}

export async function message(projectId: string, sha: string, repo?: string): Promise<string> {
	return text(await fetch(projectUrl(projectId, scoped(`commit/${sha}/message`, repo))));
}

export async function stage(projectId: string, paths: string[]): Promise<void> {
	await post(projectId, 'stage', { paths });
}

export async function unstage(projectId: string, paths: string[]): Promise<void> {
	await post(projectId, 'unstage', { paths });
}

export async function discard(projectId: string, paths: string[]): Promise<void> {
	await post(projectId, 'discard', { paths });
}

/** Commits, handing over what git and its hooks have printed so far as each line arrives. */
export async function commit(projectId: string, message: string, onoutput: (output: string) => void, repo?: string): Promise<void> {
	const response = await post(projectId, 'commit', { message }, repo);
	const reader = response.body!.pipeThrough(new TextDecoderStream()).getReader();
	let [buffered, output, ok] = ['', '', false];
	for (let read = await reader.read(); !read.done; read = await reader.read()) {
		const lines = (buffered + read.value).split('\n');
		buffered = lines.pop()!;
		for (const line of lines) {
			const event: { output?: string; ok?: boolean } = JSON.parse(line);
			if (event.output !== undefined) onoutput((output += event.output));
			ok = event.ok ?? ok;
		}
	}
	if (!ok) throw new RequestError(400, output.trim() || 'git commit failed');
}

export async function undo(projectId: string, repo?: string): Promise<string> {
	return (await post(projectId, 'undo', undefined, repo)).json();
}

export async function reword(projectId: string, sha: string, message: string, repo?: string): Promise<void> {
	await post(projectId, 'reword', { sha, message }, repo);
}

export async function squash(projectId: string, sha: string, head: string, message: string, force: boolean, repo?: string): Promise<void> {
	await post(projectId, 'squash', { sha, head, message, force }, repo);
}

export async function regroupable(projectId: string, sha: string, repo?: string): Promise<Regroupable> {
	return json(await fetch(projectUrl(projectId, scoped('regroup', repo, { sha }))));
}

export async function regroup(projectId: string, head: string, oldest: string, groups: { newest: string; message?: string }[], force: boolean, repo?: string): Promise<void> {
	await post(projectId, 'regroup', { head, oldest, groups, force }, repo);
}

export async function draft(projectId: string, repo?: string): Promise<string> {
	return (await post(projectId, 'draft', undefined, repo)).json();
}

export async function sync(projectId: string, action: 'fetch' | 'pull' | 'push' | 'publish', repo?: string): Promise<void> {
	await post(projectId, action, undefined, repo);
}

/** Fast-forwards the default branch to origin's without switching to it. */
export async function pullTrunk(projectId: string): Promise<void> {
	await post(projectId, 'trunk');
}

export async function switchBranch(projectId: string, branch: string): Promise<void> {
	await post(projectId, 'switch', { branch });
}

export async function createBranch(projectId: string, branch: string): Promise<void> {
	await post(projectId, 'branch', { branch });
}

export async function stashes(projectId: string, repo?: string): Promise<Stash[]> {
	return json(await fetch(projectUrl(projectId, scoped('stashes', repo))));
}

export async function stash(projectId: string, repo?: string): Promise<void> {
	await post(projectId, 'stashes', undefined, repo);
}

export async function unstash(projectId: string, index: number, action: 'pop' | 'apply' | 'drop', repo?: string): Promise<void> {
	await post(projectId, `stashes/${index}/${action}`, undefined, repo);
}

async function post(projectId: string, action: string, body?: unknown, repo?: string): Promise<Response> {
	const init = body === undefined ? { method: 'POST' } : { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) };
	const response = await fetch(projectUrl(projectId, scoped(action, repo)), init);
	if (!response.ok) throw new RequestError(response.status, await response.text());
	return response;
}

export async function log(projectId: string, cursor?: string, repo?: string): Promise<Log> {
	return json(await fetch(projectUrl(projectId, scoped('log', repo, cursor ? { cursor } : {}))));
}

export async function commitFiles(projectId: string, sha: string, repo?: string): Promise<Change[]> {
	return json(await fetch(projectUrl(projectId, scoped(`commit/${sha}`, repo))));
}

export function showUrl(projectId: string, sha: string, path: string): string {
	return projectUrl(projectId, `git/show?${new URLSearchParams({ sha, path })}`);
}

export async function show(projectId: string, sha: string, path: string, required = false): Promise<string> {
	return text(await fetch(showUrl(projectId, sha, path) + (required ? '&required=true' : '')));
}

export async function compare(projectId: string, target: string, source: string, totals: boolean): Promise<Comparison> {
	return json(await fetch(projectUrl(projectId, `git/compare?${new URLSearchParams({ target, source, totals: String(totals) })}`)));
}

export async function refs(projectId: string): Promise<Refs> {
	return json(await fetch(projectUrl(projectId, 'git/refs')));
}

export type CloudStep = 'create' | 'install' | 'repository' | 'carry' | 'toolkit';

type CloudLine = { step: CloudStep } | { error: string } | { projectId: string; host: string };

/** Resolves to the new Project's id; with `onstep`, creates it on a Cloud Host and reports each step. */
export async function createWorktree(projectId: string, from: string, branch?: string, onstep?: (step: CloudStep) => void): Promise<string> {
	const init = { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ branch, from, cloud: onstep && 'sprite' }) };
	const response = await fetch(projectUrl(projectId, 'worktrees'), init);
	if (!onstep) return (await json<{ projectId: string }>(response)).projectId;
	if (!response.ok || !response.body) throw new RequestError(response.status, await response.text());
	let pending = '';
	for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
		const lines = (pending + chunk).split('\n');
		pending = lines.pop()!;
		for (const line of lines.filter(Boolean).map((text) => JSON.parse(text) as CloudLine)) {
			if ('step' in line) onstep(line.step);
			else if ('error' in line) throw new Error(line.error);
			else return hostedId(line.projectId, line.host);
		}
	}
	throw new Error('Creating the Cloud Host stopped without an answer.');
}

export type Losses = { count: number; examples: string[] };
export type DeletionWarning = { cloud: string } | {
	confirmation: string;
	path: string;
	branch: string | null;
	commits: Losses;
	files: Losses;
	ignored: Losses;
};

export async function deleteWorktree(projectId: string, warning?: DeletionWarning): Promise<DeletionWarning | undefined> {
	const host = hostOf(projectId);
	const retry = warning && 'confirmation' in warning ? `?confirmation=${encodeURIComponent(warning.confirmation)}` : '';
	const url = host ? `/api/cloud-hosts/${encodeURIComponent(host)}?force=${!!warning && 'cloud' in warning}` : projectUrl(projectId, `worktree${retry}`);
	const response = await fetch(url, { method: 'DELETE' });
	if (response.status === 409) return host ? { cloud: await response.text() } : response.json();
	if (!response.ok) throw new RequestError(response.status, await response.text());
}

export function split(path: string) {
	const slash = path.lastIndexOf('/');
	return { name: path.slice(slash + 1), dir: path.slice(0, slash + 1) };
}

async function text(response: Response): Promise<string> {
	if (!response.ok) throw new RequestError(response.status, await response.text());
	return response.text();
}

/** HEAD's copy of a file, read at the commit a status named; empty before the first commit. */
export async function baseline(projectId: string, commit: string | undefined, path: string): Promise<string> {
	return commit ? show(projectId, commit, path) : '';
}
