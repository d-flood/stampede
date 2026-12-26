<script lang="ts">
	import type { Marks } from '#lib/attention.ts';
	import { ownerKey, type Chat, type FoundSession, type Session } from '#lib/device.svelte.ts';
	import { nonProjectLabel } from '#lib/assistants.svelte.ts';
	import ChatItem from '#lib/shell/ChatItem.svelte';
	import SessionPreview from '#lib/shell/SessionPreview.svelte';
	import { RECENT } from '#lib/shell/new-tab.ts';
	import { formatSize } from '#lib/size.ts';
	import { grouped, openMatches, outOfDate, PANE_MIN, projectName, SessionPages, SessionSearch, sessionKey, type Searching } from '#lib/shell/session-search.svelte.ts';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import type { Status } from '#lib/ui/TabMarks.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import { Command } from 'bits-ui';
	import { tick } from 'svelte';

	type Props = {
		label: string;
		sessions?: Session[];
		reading?: boolean;
		history?: boolean;
		wide?: boolean;
		search: Searching;
		labels?: Map<string, string>;
		selectable?(session: Session): boolean;
		status?(chat: Chat): Status;
		marks?: Map<string, Marks>;
		onchat(chat: Chat): void;
		onsession(session: Session | FoundSession, query?: string): void;
	};

	let { label, sessions = [], reading = false, history = false, wide = $bindable(false), search, labels, selectable, status, marks, onchat, onsession }: Props = $props();

	let query = $state('');
	let command: Command.Root | undefined;
	const host = new SessionSearch(
		() => search,
		async () => {
			await tick();
			command?.updateSelectedToIndex(0);
		}
	);
	const pages = new SessionPages();
	const device = $derived(search.device);
	const projectId = $derived(search.projectId);
	const typed = $derived(query.trim());
	const held = $derived(history ? pages.rows : sessions);
	const loading = $derived(!typed && (history ? pages.reading : reading));
	const covered = $derived(typed ? host.coverage : history ? pages.coverage : undefined);
	const found = $derived(typed ? grouped(host.found, held, typed, search) : undefined);
	const open = $derived(found ? openMatches(search, typed, [...found.here, ...found.other]) : undefined);
	const past = $derived<(Session | FoundSession)[]>(found ? [...found.here, ...found.other] : held);
	let height = $state(0);
	let width = $state(0);
	let highlighted = $state('');
	const paned = $derived(!!typed && past.length > 0 && width >= PANE_MIN);
	const previewed = $derived(paned ? past.find((session) => `session:${sessionKey(session)}` === highlighted) : undefined);
	const days = $derived.by(() => {
		const midnight = new Date().setHours(0, 0, 0, 0);
		return [
			{ day: 'Today', sessions: past.filter((session) => session.updatedAt >= midnight) },
			{ day: 'Earlier', sessions: past.filter((session) => session.updatedAt < midnight) }
		];
	});
	const dated = $derived(days.every(({ sessions }) => sessions.length));

	$effect(() => {
		if (history && !typed) return pages.watch(device, projectId);
	});

	$effect(() => {
		wide = history && !!typed;
		return () => (wide = false);
	});

	function chatProject(chat: Chat) {
		const owner = ownerKey(chat);
		return nonProjectLabel(owner) ?? (owner === projectId ? undefined : labels?.get(owner));
	}

	function dismiss(session: Session) {
		if (history) pages.rows = pages.rows.filter((row) => sessionKey(row) !== sessionKey(session));
		device.send({ type: 'sessions.dismiss', key: session.key });
	}

	function nextPage(node: HTMLElement) {
		const observer = new IntersectionObserver(([entry]) => {
			if (entry.isIntersecting && !typed) pages.more(search);
		}, { root: node.closest('.list'), rootMargin: '0px 0px 50%' });
		observer.observe(node);
		return () => observer.disconnect();
	}
</script>

{#snippet heading(text: string)}
	<Command.GroupHeading>
		{#snippet child({ props })}
			<ListLabel {...props} size="md">{text}</ListLabel>
		{/snippet}
	</Command.GroupHeading>
{/snippet}

{#snippet session(session: Session | FoundSession)}
	{@const here = !typed || session.project?.id === projectId}
	{@const chat = session.chatId ? search.chats.find((chat) => chat.id === session.chatId) : undefined}
	{@const disabled = !chat && selectable?.(session) === false}
	{@const value = `session:${sessionKey(session)}`}
	<ChatItem
		{chat}
		highlighted={highlighted === value}
		{value}
		agent={session.key.agent}
		title={chat?.title ?? session.title}
		open={!!session.chatId}
		status={chat ? status?.(chat) : undefined}
		time={session.updatedAt}
		project={chat ? chatProject(chat) : here ? undefined : projectName(session, labels)}
		excerpt={'excerpt' in session && session.excerpt ? { ...session.excerpt, matches: session.matches } : undefined}
		ended={!!session.ended}
		{...(chat && marks?.get(chat.id))}
		{disabled}
		size="md"
		onselect={disabled ? undefined : () => chat ? onchat(chat) : onsession(session, typed || undefined)}
		ondismiss={() => dismiss(session)}
	/>
{/snippet}

{#snippet matches(name: string, chats: Chat[], hits: FoundSession[])}
	{#if chats.length || hits.length}
		<Command.Group class="group">
			{@render heading(name)}
			<Command.GroupItems>
				{#each chats as chat (chat.id)}
					<ChatItem
						{chat}
						highlighted={highlighted === `chat:${chat.id}`}
						value="chat:{chat.id}"
						agent={chat.agent}
						title={chat.title ?? chat.rig}
						time={chat.created / 1e6}
						project={chatProject(chat)}
						status={status?.(chat)}
						fresh={!chat.title}
						{...marks?.get(chat.id)}
						open
						size="md"
						onselect={() => onchat(chat)}
					/>
				{/each}
				{#each hits as hit (sessionKey(hit))}{@render session(hit)}{/each}
			</Command.GroupItems>
		</Command.Group>
	{/if}
{/snippet}

<div class="finder" class:flush={history} bind:clientWidth={width}>
	<Command.Root bind:this={command} {label} shouldFilter={false} loop bind:value={highlighted}>
		<Command.Input value={query} placeholder={label} autocomplete="off" spellcheck={false} enterkeyhint="go">
			{#snippet child({ props })}
				<TextField {...props} data-autofocus={history || undefined} bind:value={() => query, (value) => ((query = value), host.set(value))} search bare={history} />
			{/snippet}
		</Command.Input>
		{#if loading}<div class="loading"><Loading label="Reading sessions…" /></div>{/if}
		<div class="results" class:paned>
			<Command.List>
				{#snippet child({ props })}
					<div {...props} class="list" style:height={!history && typed && !paned ? `max(${height}px, ${RECENT} * (var(--target-min) + var(--space-2)))` : undefined} bind:clientHeight={null, (value: number) => { if (!typed) height = value; }}>
						<Command.Viewport>
							{#if found && open}
								{@render matches('Sessions', open.here, found.here)}
								{@render matches('Other Projects', open.other, found.other)}
							{:else}
								{#each days as { day, sessions: listed } (day)}
									{#if dated}<ListLabel sub aria-hidden="true">{day}</ListLabel>{/if}
									{#each listed as item (sessionKey(item))}{@render session(item)}{/each}
								{/each}
								{#if history && pages.next}
									{#key pages.rows}<div {@attach nextPage}><Loading label="Reading older sessions…" /></div>{/key}
								{/if}
							{/if}
							{#if !past.length && !open?.here.length && !open?.other.length && !loading && !(typed && (host.pending || host.indexing))}
								<div class="empty"><ListLabel element="p">{typed ? 'No matches' : 'No past sessions'}</ListLabel></div>
							{/if}
						</Command.Viewport>
					</div>
				{/snippet}
			</Command.List>
			{#if paned}<div class="pane"><SessionPreview device={search.device} session={previewed} /></div>{/if}
		</div>
		{#if covered}
			{@const indexing = covered.indexed < covered.total}
			{@const stale = outOfDate(covered)}
			{#if indexing || stale || history}
				<div class="coverage">
					{#if indexing}
						<Loading label="Indexing {covered.indexed.toLocaleString()} of {covered.total.toLocaleString()} Sessions" />
					{:else if history}
						<p>{covered.ended.toLocaleString()} Ended {covered.ended === 1 ? 'Session' : 'Sessions'} · {formatSize(covered.bytes.index + covered.bytes.archive)}</p>
					{/if}
					{#if stale}<p>{stale}</p>{/if}
				</div>
			{/if}
		{/if}
	</Command.Root>
</div>

<style>
	.finder.flush {
		display: flex;
		flex-direction: column;
		min-height: 0;
		--bare-inset: calc(var(--space-2) + var(--space-3));
		--bare-gap: var(--space-3);
	}

	.flush :global([data-command-root]) {
		display: flex;
		flex-direction: column;
		min-height: 0;
	}

	.loading {
		margin-top: var(--space-2);
	}

	.flush .loading {
		padding-inline: var(--bare-inset);
	}

	.coverage {
		display: grid;
		gap: var(--space-1);
		margin-top: var(--space-2);
	}

	.coverage p {
		margin: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.flush .coverage {
		margin: 0;
		padding: var(--space-2) var(--bare-inset);
		border-top: var(--border-width) solid var(--border);
	}

	.list {
		margin: var(--space-3) calc(-1 * var(--space-3)) 0;
		overflow-y: auto;
	}

	.paned {
		display: grid;
		grid-template-columns: minmax(0, 1fr) minmax(0, 1.15fr);
		gap: var(--space-4);
		height: min(26rem, 55dvh);
		margin-top: var(--space-3);
	}

	.paned .list {
		margin-top: 0;
	}

	.pane {
		display: flex;
		min-height: 0;
		overflow: hidden;
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
	}

	.flush .list {
		margin: 0;
		padding: var(--space-2);
		max-height: min(26rem, 55dvh);
	}

	.finder :global(.group + .group) {
		margin-top: var(--space-2);
	}

	.finder :global(.group .caption.md) {
		min-height: var(--control-min);
		padding-bottom: var(--space-1);
	}

	.flush .paned {
		margin: 0;
		gap: 0;
	}

	.flush .pane {
		border: none;
		border-radius: 0;
	}

	.empty {
		padding-inline: var(--space-1);
	}

	/* The highlighted row is what Enter opens, so it only shows while the list is in use. */
	.finder:not(:focus-within, :hover) :global(.item[data-selected]) {
		background: none;
	}
</style>
