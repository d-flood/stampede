<script lang="ts">
	import { nameOf, revisions } from '#lib/assistants.svelte.ts';
	import { hostName } from '#lib/config.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { decide, inspect, interpreters, lacking, problem, run, type Action, type Address, type Interpreter, type Review, type Revision } from '#lib/integrations.svelte.ts';
	import { ago } from '#lib/chat/sessions.ts';
	import Dependents from '#lib/integrations/Dependents.svelte';
	import ServerCondition from '#lib/integrations/ServerCondition.svelte';
	import Source from '#lib/integrations/Source.svelte';
	import { basename } from '#lib/paths.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import BookOpenText from '~icons/ph/book-open-text';
	import FileCode from '~icons/ph/file-code';
	import Plugs from '~icons/ph/plugs';

	/** `pending` reviews the revision that waits for a decision; otherwise it shows the one in use. */
	let { integrationId, name, pending = false, twin = false, onrun }: { integrationId: string; name: string; pending?: boolean; /** Whether its Assistant already uses another integration by this name. */ twin?: boolean; onrun(terminalId: string): void } = $props();

	const id = $props.id();

	let review = $state.raw<Review>();
	/** A newer proposal than the one on screen, which the user must ask for before deciding on it. */
	let newer = $state.raw<Review>();
	let error = $state<string>();
	let busy = $state<Action['action'] | 'run'>();
	let part = $state<'diff' | 'text'>('diff');
	let reading = $state(false);
	let removing = $state(false);
	let keepSecrets = $state(false);
	let running = $state(false);
	let args = $state('');

	const who = $derived(nameOf(review?.assistant));
	const revision = $derived(pending ? review?.pending : review?.active);
	const text = $derived(pending ? review?.pendingText : review?.activeText);
	const program = $derived(pending ? review?.pendingProgram : review?.activeProgram);
	const update = $derived(pending && !!review?.active);
	const diff = $derived(update ? review?.diff : undefined);
	const interpreter = $derived(revision && 'interpreter' in revision ? revision.interpreter : undefined);
	const path = $derived(interpreter ? `${revision!.kind}.${interpreters[interpreter].extension}` : revision?.kind === 'server' ? 'server.json' : 'SKILL.md');
	const address = $derived(revision?.kind === 'server' && !interpreter && text ? (JSON.parse(text) as Address) : undefined);
	const remote = $derived(address?.transport === 'http' ? new URL(address.url) : undefined);
	const exposed = $derived(remote?.protocol === 'http:' && !['localhost', '127.0.0.1', '[::1]'].includes(remote.hostname));
	const server = $derived(pending || review?.disabled ? undefined : review?.server);
	const secrets = $derived(review?.server?.credentials.some(({ savedAt }) => savedAt));
	const dependents = $derived(pending && !update ? [] : (review?.dependents ?? []));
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
		if (review?.disabled) return 'Turned off';
		if (!server) return 'Approved';
		if (server.runtimes.some(({ terminalId }) => terminalId)) return 'Setting up';
		return server.checking ? 'Checking' : lacking(server) ? 'Needs setup' : problem(server) ? 'Needs repair' : server.report ? 'Connected' : 'Not checked';
	});
	const lines = $derived(text?.trimEnd().split('\n').length ?? 0);
	const changes = $derived(revisions('integrated'));
	const claims = $derived.by(() => {
		if (!revision) return [];
		const { source, version, dependencies, access, risks } = revision.claims;
		return [
			{ label: 'Written by', values: [source ?? (revision.origin.own ? who : 'The Chat')] },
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
	const settle = (action: 'decline' | 'disable' | 'enable') => attempt(action, () => decide(integrationId, { action, revision: revision!.revision }));
	const remove = () => attempt('remove', () => decide(integrationId, { action: 'remove', revision: revision!.revision, keepSecrets: secrets && keepSecrets }));
	const restore = ({ revision, digest }: Revision) => attempt('restore', () => decide(integrationId, { action: 'restore', revision, digest }));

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
					<InlineWarning>Approving connects to {remote.host}, now and whenever {who} uses it. Whoever runs it sees what {who} sends, and can change what its tools do.{exposed ? ' Its address isn’t encrypted, so others on the network could read or alter that.' : ''} Its tools stay off until you turn each one on.</InlineWarning>
				{:else if revision.kind === 'server'}
					<InlineWarning>Approving starts this program, now and whenever {who} uses it, with your account’s full access to this Host. Stampede won’t start it once {interpreter ? 'its code' : 'a file named below'} changes, but can’t check what it loads or downloads. Its tools stay off until you turn each one on.</InlineWarning>
				{:else}
					<p>A skill is instructions, not a program. Once you approve it, {who} reads it when a task calls for it.</p>
				{/if}
				{#if twin}<InlineWarning>{who} already uses something else called “{revision.name}”. This would be a second one, not a new version.</InlineWarning>{/if}
			{/if}
			<dl>
				<dt>For</dt>
				<dd>{who} on {hostName() ?? 'this Host'}</dd>
				<dt>From</dt>
				<dd title={revision.origin.project}>“{revision.origin.title}” in {revision.origin.own ? who : revision.origin.project ? basename(revision.origin.project, hostInfo()) : 'the Drawer'}</dd>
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
					<dd>{interpreters[interpreter].name}{#if program}{' · '}<code>{program}</code>{:else}, which this Host doesn’t have{/if}</dd>
				{/if}
				{#if pending && review?.pendingRuntimes?.length}
					<dt>Needs programs</dt>
					<dd>{#each review.pendingRuntimes as { program, needs, path } (program)}<div>{program} {needs}{#if path}{' · '}<code>{path}</code>{:else}, which this Host doesn’t have. You review how to install it after approving.{/if}</div>{/each}</dd>
				{/if}
				{#if revision.kind === 'server' && revision.credentials.length}
					<dt>Needs secrets</dt>
					<dd>{revision.credentials.join(', ')}{#if pending}<div>You enter {revision.credentials.length === 1 ? 'it' : 'them'} here{update ? ', again,' : ''} after approving, never in a Chat.</div>{/if}</dd>
				{/if}
				{#if rigs.length}
					<dt>Rigs</dt>
					<dd>{#each rigs as line (line)}<div>{line}</div>{/each}</dd>
				{/if}
			</dl>
			{#if off.length}<p>After you change a Rig’s settings, a Thread on it needs a new Session.</p>{/if}
			{#if !pending && review?.disabled}<p>{revision.kind === 'server' ? `${who} can’t use it, and Stampede won’t start or contact it` : revision.kind === 'skill' ? `${who} won’t read it` : 'It can’t be run'} until you turn it on again.</p>{/if}
			{#if !pending && review?.previous && !server?.checking}
				{@const { previous } = review}
				<InlineWarning>This update hasn’t worked yet. Revision {previous.revision} is kept, with your choices{previous.kind === 'server' && previous.credentials.length ? ' and secrets' : ''}, until it does.</InlineWarning>
				<div class="actions"><Button disabled={!!busy} busy={busy === 'restore'} onclick={() => restore(previous)}>Go back to revision {previous.revision}</Button></div>
			{/if}
			{#if dependents.length}<Dependents {dependents}>{update ? 'Approving this update ends their approval, until you review what each would call then.' : 'Turning this off pauses them. Updating or removing it ends their approval.'}</Dependents>{/if}
			{#if server}<ServerCondition {integrationId} revision={revision.revision} {name} {server} host={remote?.host} {exposed} {onrun} />{/if}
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
					{#if diff && part === 'diff'}<Source label="Changes to {name}" code={diff} {path} diff />
					{:else}<Source label="Text of {name}" code={text} {path} />{/if}
				{/if}
			{/if}
			{#if text === undefined}
				<InlineWarning role="alert">Its stored file no longer matches what was {pending ? 'submitted' : 'approved'}, so it can’t be {pending ? 'approved' : 'used'}. Ask {who} for a new version{pending ? '' : ', or remove it'}.</InlineWarning>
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
				<p>{revision.kind === 'skill' ? `${who} will stop using this skill` : revision.kind === 'server' ? `${who} will lose this server’s tools and your choices for them${secrets && !keepSecrets ? ', the secrets you entered for it are deleted from this Host' : ''}` : 'You won’t be able to run this script'}, and its text is deleted{review?.pending ? ', along with the update waiting for review' : ''}.{dependents.length ? ` ${dependents.length === 1 ? 'The Automation' : `The ${dependents.length} Automations`} above will stop.` : ''}</p>
				{#if secrets}
					<div class="keep">
						<label for="{id}-keep">Keep its secrets on this Host, to delete later</label>
						<Toggle id="{id}-keep" bind:checked={keepSecrets} />
					</div>
				{/if}
				<div class="actions">
					<Button variant="danger" disabled={!!busy} busy={busy === 'remove'} onclick={remove}>Remove {revision.kind}</Button>
					<Button variant="ghost" disabled={!!busy} onclick={() => (removing = false)}>Keep</Button>
				</div>
			{:else if !running}
				<div class="actions">
					{#if revision.kind === 'script'}<Button variant="primary" disabled={text === undefined || !program || review?.disabled} onclick={() => (running = true)}>Run…</Button>{/if}
					{#if text !== undefined}<Button aria-expanded={reading} onclick={() => (reading = !reading)}>{reading ? 'Hide text' : 'Show text'}</Button>{/if}
					<Button disabled={!!busy} busy={busy === 'disable' || busy === 'enable'} onclick={() => settle(review?.disabled ? 'enable' : 'disable')}>{review?.disabled ? 'Turn on' : 'Turn off'}</Button>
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

	.keep {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-4);
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
