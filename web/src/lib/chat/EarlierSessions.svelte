<script lang="ts">
	import type { Report } from '#lib/automations.svelte.ts';
	import type { Began, Link } from '#lib/assistants.svelte.ts';
	import { earlierPage, latestPage } from '#lib/chat/pages.ts';
	import { agentNames } from '#lib/chat/sessions.ts';
	import Transcript from '#lib/chat/Transcript.svelte';
	import type { Agent } from '#lib/config.svelte.ts';
	import type { AnsweredQuestions, Device, Item, ServerMessage } from '#lib/device.svelte.ts';
	import { sessionKey } from '#lib/shell/session-search.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import { onMount, tick } from 'svelte';

	type Next = { agent: Agent; began?: Began };
	type Loaded = { start: number; items: Item[]; answered: AnsweredQuestions[] };

	let { device, threadId, sessions, continuous = false, next, reports, active }: {
		device: Device;
		threadId: string;
		sessions: Link[];
		continuous?: boolean;
		/** The Session that follows `sessions`, if one does. */
		next?: Next;
		/** What Automations left in each Session, by its `sessionKey`. */
		reports?: ReadonlyMap<string, (Report & { after: number })[]>;
		active: boolean;
	} = $props();

	let root = $state<HTMLElement>();
	let loaded = $state.raw<Record<string, Loaded>>({});
	let missing = $state.raw<ReadonlySet<string>>(new Set());
	let connections = $state(0);

	const segments = $derived(sessions.map(({ key }, index) => {
		const after = sessions[index + 1];
		return { id: sessionKey({ key }), key, next: after ? { agent: after.key.agent, began: after.began } : next };
	}));
	/** The latest Session with messages still to load. */
	const due = $derived(segments.findLastIndex(({ id }) => !missing.has(id) && loaded[id]?.start !== 0));
	const shown = $derived(segments.slice(Math.max(due, 0)));

	$effect(() => {
		if (!active || due < 0 || !root) return;
		void connections;
		const { id, key } = segments[due];
		const before = loaded[id]?.start;
		const observer = new IntersectionObserver(([entry]) => {
			if (!entry.isIntersecting) return;
			observer.disconnect();
			device.send({ type: 'thread.earlier', threadId, key, before });
		}, { root: root.closest('.transcript'), rootMargin: '600px 0px' });
		observer.observe(root.firstElementChild!);
		return () => observer.disconnect();
	});

	onMount(() => device.listen({ message }));

	function message(message: ServerMessage) {
		if (message.type === 'hello') connections++;
		else if (message.type === 'thread.earlier' && message.threadId === threadId) void add(message);
		else if (message.type === 'thread.earlier.error' && message.threadId === threadId) missing = new Set([...missing, sessionKey(message)]);
	}

	async function add({ key, before, start, items, answered }: Extract<ServerMessage, { type: 'thread.earlier' }>) {
		const id = sessionKey({ key });
		const held = loaded[id];
		// A request repeated after reconnecting may be answered twice.
		if (before !== (held?.start ?? null)) return;
		const scroller = root?.closest('.transcript');
		// Browsers don't anchor scrolling at offset 0, so a Session added above would push the reader's place down.
		const height = !held && scroller?.scrollTop === 0 ? scroller.scrollHeight : undefined;
		loaded = { ...loaded, [id]: { start, answered, items: held ? earlierPage({ start, items }, held.items) : latestPage({ start, items }) } };
		await tick();
		if (scroller && height !== undefined) scroller.scrollTop += scroller.scrollHeight - height;
	}

	function retry(id: string) {
		missing = new Set([...missing].filter((other) => other !== id));
	}
</script>

<div class="sessions" data-earlier bind:this={root}>
	<div class="edge"></div>
	{#each shown as { id, key, next } (id)}
		{@const session = loaded[id]}
		{@const agent = agentNames[key.agent]}
		<section aria-label="Earlier {agent} Session">
			{#if session}
				<Transcript thread={threadId} items={session.items} answered={session.answered} reports={reports?.get(id)} agent={key.agent} {active} hidden={!active} />
			{:else if missing.has(id)}
				<div class="missing"><p>These {agent} messages couldn’t be read.</p><Button size="sm" onclick={() => retry(id)}>Try again</Button></div>
			{:else}
				<div class="missing"><Loading label="Loading earlier messages…" /></div>
			{/if}
		</section>
		{#if next && (!continuous || next.began)}
			<div class="boundary">
				<h3>New {agentNames[next.agent]} Session</h3>
				<p>{next.began === 'handoff' ? 'It got only the Handoff below. The messages above are history.' : next.began === 'clean' ? 'It started clean. The messages above are history.' : 'The messages above are history.'}</p>
			</div>
		{/if}
	{/each}
</div>

<style>
	.sessions {
		display: flex;
		flex-direction: column;
		gap: var(--space-6);
		min-width: 0;
		padding-bottom: var(--space-3);
	}

	.edge {
		height: var(--border-width);
		margin-bottom: calc(-1 * var(--space-6));
	}

	section {
		min-width: 0;
	}

	.missing {
		display: flex;
		align-items: center;
		justify-content: center;
		gap: var(--space-3);
		color: var(--muted-fg);
		font-family: var(--font-ui);
		font-size: var(--font-size-sm);
	}

	p,
	h3 {
		margin: 0;
	}

	.boundary {
		color: var(--muted-fg);
		font-family: var(--font-ui);
		font-size: var(--font-size-sm);
		text-align: center;
	}

	h3 {
		display: flex;
		align-items: center;
		gap: var(--space-3);
		color: var(--color-fg);
		font: inherit;
		font-weight: 600;
	}

	h3::before,
	h3::after {
		flex: 1;
		border-top: var(--border-width) solid var(--border);
		content: '';
	}
</style>
