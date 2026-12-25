<script lang="ts">
	import { home } from '#lib/assistants.svelte.ts';
	import Code from '#lib/chat/Code.svelte';
	import { hostName } from '#lib/config.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { decide, inspect, problem, run, type Action, type Address, type Interpreter, type Review } from '#lib/integrations.svelte.ts';
	import { ago } from '#lib/chat/sessions.ts';
	import ServerCondition from '#lib/integrations/ServerCondition.svelte';
	import { basename } from '#lib/paths.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import BookOpenText from '~icons/ph/book-open-text';
	import FileCode from '~icons/ph/file-code';
	import Plugs from '~icons/ph/plugs';

	/** `pending` reviews the revision that waits for a decision; otherwise it shows the one in use. */
	let { integrationId, name, pending = false, twin = false, onrun }: { integrationId: string; name: string; pending?: boolean; /** Whether Home already uses another integration by this name. */ twin?: boolean; onrun(terminalId: string): void } = $props();

	const id = $props.id();
	const interpreters: Record<Interpreter, string> = { sh: 'sh', bash: 'Bash', python: 'Python', node: 'Node.js', powershell: 'PowerShell' };
	const extensions: Record<Interpreter, string> = { sh: 'sh', bash: 'sh', python: 'py', node: 'js', powershell: 'ps1' };

	let review = $state.raw<Review>();
	/** A newer proposal than the one on screen, which the user must ask for before deciding on it. */
	let newer = $state.raw<Review>();
	let error = $state<string>();
	let busy = $state<Action['action'] | 'run'>();
	let part = $state<'diff' | 'text'>('diff');
	let reading = $state(false);
	let removing = $state(false);
	let running = $state(false);
	let args = $state('');

	const revision = $derived(pending ? review?.pending : review?.active);
	const text = $derived(pending ? review?.pendingText : review?.activeText);
	const program = $derived(pending ? review?.pendingProgram : review?.activeProgram);
	const update = $derived(pending && !!review?.active);
	const diff = $derived(update ? review?.diff : undefined);
	const interpreter = $derived(revision && 'interpreter' in revision ? revision.interpreter : undefined);
	const path = $derived(interpreter ? `${revision!.kind}.${extensions[interpreter]}` : revision?.kind === 'server' ? 'server.json' : 'SKILL.md');
	const address = $derived(revision?.kind === 'server' && !interpreter && text ? (JSON.parse(text) as Address) : undefined);
	const remote = $derived(address?.transport === 'http' ? new URL(address.url) : undefined);
	const exposed = $derived(remote?.protocol === 'http:' && !['localhost', '127.0.0.1', '[::1]'].includes(remote.hostname));
	const server = $derived(pending ? undefined : review?.server);
	const off = $derived(pending ? [] : (review?.rigs ?? []).filter(({ supported }) => !supported).map(({ name }) => name));
	const rigs = $derived.by(() => {
		const usable = server ? (review?.rigs ?? []).filter(({ supported }) => supported) : [];
		const used = usable.filter(({ usedAt }) => usedAt);
		const untried = usable.filter(({ usedAt }) => !usedAt).map(({ name }) => name);
		return [
			...used.map(({ name, usedAt }) => `Worked on ${name} ${ago(usedAt!)}`),
			...(untried.length ? [`Not tried on ${untried.length > 3 ? `${untried.length} ${used.length ? 'others' : 'Rigs'}` : untried.join(', ')}`] : []),
			...(off.length ? [`Off in the settings of ${off.join(', ')}`] : [])
		];
	});
	const status = $derived.by(() => {
		if (pending) return update ? 'Update to review' : 'Needs review';
		if (!server) return 'Approved';
		return server.checking ? 'Checking' : problem(server) ? 'Needs repair' : server.report ? 'Connected' : 'Not checked';
	});
	const lines = $derived(text?.trimEnd().split('\n').length ?? 0);
	const changes = $derived(home()?.integrated);
	const claims = $derived.by(() => {
		if (!revision) return [];
		const { source, version, dependencies, access, risks } = revision.claims;
		return [
			{ label: 'Written by', values: [source ?? (revision.origin.own ? 'Home' : 'The Chat')] },
			...(version ? [{ label: 'Version', values: [version] }] : []),
			{ label: 'Needs', values: dependencies },
			{ label: 'Uses', values: access },
			{ label: 'Risks', values: risks }
		];
	});

	$effect(() => {
		void changes;
		let stale = false;
		inspect(integrationId).then((found) => {
			if (stale) return;
			if (pending && review?.pending && found.pending && found.pending.revision !== review.pending.revision) newer = found;
			else review = found;
		}, (caught: Error) => !stale && (error = caught.message));
		return () => (stale = true);
	});

	async function attempt(action: NonNullable<typeof busy>, work: () => Promise<void>) {
		if (busy) return;
		busy = action;
		error = undefined;
		try {
			await work();
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			busy = undefined;
		}
	}

	const approve = () => attempt('approve', () => decide(integrationId, { action: 'approve', revision: revision!.revision, digest: revision!.digest }));
	const settle = (action: 'decline' | 'remove') => attempt(action, () => decide(integrationId, { action, revision: revision!.revision }));

	function launch(event: SubmitEvent) {
		event.preventDefault();
		void attempt('run', async () => onrun(await run(integrationId, revision!, args.split('\n').filter(Boolean))));
	}

	function showNewer() {
		review = newer;
		newer = undefined;
		error = undefined;
		part = 'diff';
	}
</script>

{#snippet contents()}
	{#if diff && part === 'diff'}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex (A scrolling region needs keyboard access.) -->
		<div class="code" role="region" aria-label="Changes to {name}" tabindex="0"><Code code={diff} {path} diff /></div>
	{:else if text !== undefined}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex (A scrolling region needs keyboard access.) -->
		<pre class="code" role="region" aria-label="Text of {name}" tabindex="0"><Code code={text.replace(/\n$/, '')} {path} /></pre>
	{/if}
{/snippet}

<Card element="div" role="group" aria-labelledby="{id}-name">
	<div class="integration">
		<header>
			<span class="icon">{#if revision?.kind === 'script'}<FileCode aria-hidden="true" />{:else if revision?.kind === 'server'}<Plugs aria-hidden="true" />{:else}<BookOpenText aria-hidden="true" />{/if}</span>
			<h4 id="{id}-name">{revision?.name ?? name}</h4>
			<span class={['status', { waiting: !['Approved', 'Connected'].includes(status) }]}><Badge tone="soft">{status}</Badge></span>
		</header>
		{#if revision}
			<p class="description">{revision.description}</p>
			{#if pending}
				{#if revision.kind === 'script'}
					<InlineWarning>This is executable code. Approving doesn’t run it: it runs only when you press Run here, with your account’s full access to this Host.</InlineWarning>
				{:else if remote}
					<InlineWarning>Approving connects to {remote.host}, now and whenever Home uses it. Whoever runs it sees what Home sends, and can change what its tools do.{exposed ? ' Its address isn’t encrypted, so others on the network could read or alter that.' : ''} Its tools stay off until you turn each one on.</InlineWarning>
				{:else if revision.kind === 'server'}
					<InlineWarning>Approving starts this program, now and whenever Home uses it, with your account’s full access to this Host. Stampede won’t start it once {interpreter ? 'its code' : 'a file named below'} changes, but can’t check what it loads or downloads. Its tools stay off until you turn each one on.</InlineWarning>
				{:else}
					<p>A skill is instructions, not a program. Once you approve it, Home reads it when a task calls for it.</p>
				{/if}
				{#if twin}<InlineWarning>Home already uses something else called “{revision.name}”. This would be a second one, not a new version.</InlineWarning>{/if}
			{/if}
			<dl>
				<dt>For</dt>
				<dd>Home on {hostName() ?? 'this Host'}</dd>
				<dt>From</dt>
				<dd title={revision.origin.project}>“{revision.origin.title}” in {revision.origin.own ? 'Home' : revision.origin.project ? basename(revision.origin.project, hostInfo()) : 'the Drawer'}</dd>
				<dt>Revision</dt>
				<dd title="SHA-256 {revision.digest}">{revision.revision} · <code>{revision.digest.slice(0, 12)}</code></dd>
				{#if remote}
					<dt>Connects to</dt>
					<dd><code>{address?.transport === 'http' ? address.url : ''}</code></dd>
				{:else if address?.transport === 'stdio'}
					<dt>Runs</dt>
					<dd><code>{[address.program, ...address.arguments].join(' ')}</code>{#if !program}<div>This Host doesn’t have {address.program}.</div>{/if}</dd>
				{:else if interpreter}
					<dt>Runs with</dt>
					<dd>{interpreters[interpreter]}{#if program}{' · '}<code>{program}</code>{:else}, which this Host doesn’t have{/if}</dd>
				{/if}
				{#if revision.kind === 'server' && revision.credentials.length}
					<dt>Needs secrets</dt>
					<dd>{revision.credentials.join(', ')}</dd>
				{/if}
				{#if rigs.length}
					<dt>Rigs</dt>
					<dd>{#each rigs as line (line)}<div>{line}</div>{/each}</dd>
				{/if}
			</dl>
			{#if off.length}<p>After you change a Rig’s settings, a Thread on it needs a new Session.</p>{/if}
			{#if server}<ServerCondition {integrationId} revision={revision.revision} {name} {server} />{/if}
			{#if pending || reading}
				<section aria-labelledby="{id}-claims">
					<h5 id="{id}-claims">What the {revision.origin.own ? 'Thread' : 'Chat'} says about it</h5>
					<p>Stampede can’t check these. Compare them with the text below.</p>
					<dl>
						{#each claims as { label, values } (label)}
							<dt>{label}</dt>
							<dd>{#each values as value}<div>{value}</div>{:else}Not stated{/each}</dd>
						{/each}
					</dl>
				</section>
				{#if text !== undefined}
					<div class="bar">
						<h5>{path === 'SKILL.md' ? 'Instructions' : address ? 'Configuration' : 'Code'} · {lines} {lines === 1 ? 'line' : 'lines'}</h5>
						{#if diff}<Segmented aria-label="Show" options={[{ value: 'diff', label: 'Changes' }, { value: 'text', label: 'Full text' }]} bind:value={part} />{/if}
					</div>
					{#if diff === ''}<p>The text is the same as the approved revision’s. Only its details changed.</p>{/if}
					{@render contents()}
				{/if}
			{/if}
			{#if text === undefined}
				<InlineWarning role="alert">Its stored file no longer matches what was {pending ? 'submitted' : 'approved'}, so it can’t be {pending ? 'approved' : 'used'}. Ask Home for a new version{pending ? '' : ', or remove it'}.</InlineWarning>
			{/if}
			{#if running}
				<form onsubmit={launch}>
					<label for="{id}-args">Arguments, one per line</label>
					<TextArea id="{id}-args" bind:value={args} rows={2} spellcheck={false} autocapitalize="off" />
					<div class="actions">
						<Button type="submit" variant="primary" disabled={!!busy || text === undefined || !program} busy={busy === 'run'}>Run in a Terminal</Button>
						<Button type="button" variant="ghost" onclick={() => (running = false)}>Back</Button>
					</div>
				</form>
			{/if}
			{#if newer}<InlineWarning role="alert">A newer version was proposed while you were reading. Review that one instead.</InlineWarning>
			{:else if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
			{#if pending}
				<div class="actions">
					{#if newer}<Button variant="primary" onclick={showNewer}>Show the new version</Button>
					{:else}<Button variant="primary" disabled={!!busy || text === undefined} busy={busy === 'approve'} onclick={approve}>Approve {update ? 'update' : revision.kind}</Button>
					<Button variant="ghost" tone="danger" disabled={!!busy} onclick={() => settle('decline')}>Decline</Button>{/if}
				</div>
			{:else if removing}
				<p>{revision.kind === 'skill' ? 'Home will stop using this skill' : revision.kind === 'server' ? 'Home will lose this server’s tools and your choices for them' : 'You won’t be able to run this script'}, and its text is deleted{review?.pending ? ', along with the update waiting for review' : ''}.</p>
				<div class="actions">
					<Button variant="danger" disabled={!!busy} busy={busy === 'remove'} onclick={() => settle('remove')}>Remove {revision.kind}</Button>
					<Button variant="ghost" disabled={!!busy} onclick={() => (removing = false)}>Keep</Button>
				</div>
			{:else if !running}
				<div class="actions">
					{#if revision.kind === 'script'}<Button variant="primary" disabled={text === undefined || !program} onclick={() => (running = true)}>Run…</Button>{/if}
					{#if text !== undefined}<Button aria-expanded={reading} onclick={() => (reading = !reading)}>{reading ? 'Hide text' : 'Show text'}</Button>{/if}
					<Button variant="ghost" tone="danger" onclick={() => (removing = true)}>Remove…</Button>
				</div>
			{/if}
		{:else if error}
			<InlineWarning role="alert">{error}</InlineWarning>
		{:else}
			<Loading label="Loading {name}…" />
		{/if}
	</div>
</Card>

<style>
	.integration,
	section,
	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
	}

	section,
	form {
		gap: var(--space-2);
	}

	header {
		display: flex;
		align-items: flex-start;
		gap: var(--space-2);
	}

	.icon {
		display: inline-flex;
		flex: none;
		align-items: center;
		height: 1lh;
		color: var(--muted-fg);
	}

	h4,
	h5,
	p {
		margin: 0;
		overflow-wrap: anywhere;
	}

	h4 {
		flex: 1;
		min-width: 0;
		font-size: inherit;
		font-weight: 600;
	}

	h5 {
		font-size: inherit;
		font-weight: 500;
	}

	.status {
		flex: none;
		color: var(--status-done);
	}

	.waiting {
		color: var(--status-waiting);
	}

	p,
	dt,
	label {
		color: var(--muted-fg);
	}

	.description {
		color: var(--color-fg);
	}

	dl {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: var(--space-1) var(--space-4);
		margin: 0;
	}

	dd {
		margin: 0;
		overflow-wrap: anywhere;
	}

	code {
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
	}

	.bar {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
	}

	.code {
		max-height: 50vh;
		margin: 0;
		padding: var(--space-2) var(--space-3);
		overflow: auto;
		border-radius: var(--radius-md);
		background: var(--color-bg);
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
		line-height: 1.5;
		overflow-wrap: anywhere;
		tab-size: 4;
	}

	.code:focus-visible {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	pre.code,
	.code :global(.code-line) {
		white-space: pre-wrap;
	}

	.code :global(.added) {
		background: color-mix(in oklab, var(--git-added) 14%, transparent);
	}

	.code :global(.removed) {
		background: color-mix(in oklab, var(--git-deleted) 14%, transparent);
	}

	.code :global(.hunk) {
		color: var(--muted-fg);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
