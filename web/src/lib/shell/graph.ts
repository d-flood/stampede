import type { Logged, Reach } from '#lib/git.ts';

export type Kind = Reach | 'wip';

type Edges = [up: Kind | undefined, down: Kind | undefined];

/** Where a History row's node sits, each lane's edges above and below it, and whether the trunk's lane curves into it. */
export type Rail = { lane: 0 | 1; kind: Kind; edges: [Edges, Edges]; join: boolean };

/**
 * Lays the current branch in lane 0 and the trunk's commits it lacks in lane 1, the lanes meeting at `base`. Each
 * edge takes the kind of the commit above it, so a commit only here hangs from a dashed line.
 */
export function lay(commits: Logged[], base: string | undefined, uncommitted: boolean, more: boolean): Rail[] {
	const lastOwn = commits.findLastIndex((commit) => !commit.side);
	const firstSide = commits.findIndex((commit) => commit.side);
	const lastSide = commits.findLastIndex((commit) => commit.side);
	const at = base === undefined ? -1 : commits.findIndex((commit) => commit.sha === base);
	const joins = firstSide >= 0 && at > lastSide;
	const end = joins ? at : firstSide >= 0 && more ? commits.length : lastSide;
	const rails: Rail[] = [];
	let above: Kind | undefined;
	if (uncommitted) {
		rails.push({ lane: 0, kind: 'wip', edges: [[undefined, lastOwn >= 0 ? 'wip' : undefined], [undefined, undefined]], join: false });
		above = 'wip';
	}
	commits.forEach((commit, index) => {
		const continues = index < lastOwn || more;
		let own: Edges;
		if (commit.side) {
			own = above && continues ? [above, above] : [undefined, undefined];
		} else {
			own = [above, continues ? commit.reach : undefined];
			above = commit.reach;
		}
		const join = joins && index === at;
		const trunk: Edges = !join && firstSide >= 0 && index >= firstSide && index <= end ? [index > firstSide ? 'trunk' : undefined, index < end ? 'trunk' : undefined] : [undefined, undefined];
		rails.push({ lane: commit.side ? 1 : 0, kind: commit.reach, edges: [own, trunk], join });
	});
	return rails;
}
