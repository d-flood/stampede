<script lang="ts">
	import { act, automations, automationsView, callOf, callsOf, history, messageOf, openAutomations, placeName, running, signsOut, statuses, when, type Action, type Automation, type Call, type Pinned, type Place, type Occurrence as Past } from '#lib/automations.svelte.ts';
	import Destination from '#lib/automations/Destination.svelte';
	import Held from '#lib/automations/Held.svelte';
	import Occurrence from '#lib/automations/Occurrence.svelte';
	import { changed, drafted, repeats, span, type Draft } from '#lib/automations/schedule.ts';
	import Schedule from '#lib/automations/Schedule.svelte';
	import Upcoming from '#lib/automations/Upcoming.svelte';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { assistants, nameOf } from '#lib/assistants.svelte.ts';
	import { openIntegrations } from '#lib/integrations.svelte.ts';
	import Source from '#lib/integrations/Source.svelte';
	import { basename } from '#lib/paths.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import { untrack } from 'svelte';
	import Bell from '~icons/ph/bell';
	import Function from '~icons/ph/function';
	import Newspaper from '~icons/ph/newspaper';
	import PaperPlaneTilt from '~icons/ph/paper-plane-tilt';
	import Plugs from '~icons/ph/plugs';
	import TerminalWindow from '~icons/ph/terminal-window';

	/** `inChat` links to the Automations view, which `viewing` says is what the user is looking at. */
	let { automation, inChat = false, viewing = false, occurrence }: { automation: Automation; inChat?: boolean; viewing?: boolean; /** The Occurrence the user came for. */ occurrence?: number } = $props();

	const id = $props.id();
	const { trigger } = $derived(automation);
	const { zone } = $derived(trigger);
	const message = $derived(messageOf(automation));
	const call = $derived(callOf(automation));
	const calls = $derived(callsOf(automation));
	const logic = $derived(automation.steps[0].kind === 'logic' ? automation.steps[0] : undefined);
	const program = $derived(automation.steps[0].kind === 'program' ? automation.steps[0] : undefined);
	const analysis = $derived(automation.steps[0].kind === 'analysis' ? automation.steps[0] : undefined);
	const prompt = $derived(automation.steps[0].kind === 'prompt' ? automation.steps[0] : undefined);
	/** Whether it does more than remind the user. */
	const works = $derived(automation.steps[0].kind !== 'notify');
	const rig = $derived(assistants().find(({ id }) => id === automation.assistant)?.defaultRig);
	const integrations = $derived(calls.filter(({ integration }, index) => calls.findIndex((other) => other.integration === integration) === index));
	/** Whether its calls warn someone, and then whether they sign them out. */
	const warning = $derived(!!call?.role);
	const signing = $derived(signsOut(automation.steps));
	const project = $derived(automation.project ?? program?.project ?? analysis?.project ?? calls[0]?.project ?? (trigger.kind === 'event' ? trigger.project : undefined));
	/** A call still being made can be cancelled until it is sent, but no longer paused. */
	const underWay = $derived(works && trigger.kind === 'once' && automation.status === 'scheduled' && automation.nextDue === undefined);
	const stopped = $derived(automation.status === 'proposed' && !!automation.held);
	const settled = $derived(automation.status === 'finished' || automation.status === 'cancelled');
	const held = $derived(automations().paused);
	const report = $derived(automation.delivery.kind === 'report' ? automation.delivery : undefined);
	const undelivered = $derived(automation.undelivered ?? []);
	const stuck = $derived(new Set(undelivered.map(({ occurrence }) => occurrence.id)));
	/** The Occurrence that stands for the reports held up already says what became of the latest. */
	const covered = $derived(!!undelivered.length && !!automation.latest?.deliveries.some(({ to, outcome }) => to && outcome === 'failed'));

	const late = $derived.by(() => {
		const does = works ? 'runs' : 'sends';
		if (trigger.kind === 'once') return `Still ${does} until ${when(automation.expiresAt!, zone)}`;
		const skips = automation.grace <= 60_000;
		if (trigger.kind === 'event') return `${skips ? 'Skipped' : `Still ${does} up to ${span(automation.grace / 60_000)} after it happened, once for the latest`}. What happens while it’s paused starts nothing`;
		return skips ? 'Skipped until its next time' : `Still ${does} up to ${span(automation.grace / 60_000)} late, once for the latest it missed`;
	});

	const roles = { read: 'Reads', find: 'Finds with', warn: 'Warns with', sign_out: 'Signs out with' };

	let pending = $state<Action['action']>();
	let error = $state<string>();
	let draft = $state<{ revision: number; message?: string; was: Draft; schedule: Draft; to?: Place; quiet?: boolean; push: boolean; aimed: boolean }>();
	const outdated = $derived(!!draft && pending !== 'edit' && draft.revision !== automation.revision);

	async function perform(action: Action) {
		if (pending) return;
		pending = action.action;
		error = undefined;
		try {
			await act(automation.id, action);
			if (action.action === 'edit') draft = undefined;
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			pending = undefined;
		}
	}

	const control = (action: 'approve' | 'pause' | 'resume' | 'cancel' | 'revoke' | 'rebind' | 'run' | 'warn') => () => perform({ action, revision: automation.revision });

	const extensions = [15, 30, 60].map((later) => ({ label: later === 60 ? '1 hour' : `${later} minutes`, onselect: () => void perform({ action: 'edit', revision: automation.revision, later }) }));

	function edit() {
		error = undefined;
		draft = { revision: automation.revision, message: works ? undefined : message, was: drafted(automation), schedule: drafted(automation), to: report?.to, quiet: works && !analysis ? automation.delivery.kind === 'quiet' : undefined, push: report?.push ?? false, aimed: false };
	}

	function save(event: SubmitEvent) {
		event.preventDefault();
		if (!draft || outdated) return;
		void perform({ action: 'edit', revision: draft.revision, message: draft.message, ...changed(draft.was, draft.schedule), late_minutes: draft.schedule.late, delivery: draft.aimed ? { to: draft.to, push: !!draft.to && draft.push, quiet: draft.quiet || undefined } : undefined });
	}

	$effect(() => {
		// Work in flight stays unseen, so an outcome that needs the user still asks for attention.
		if (viewing && automation.unseen && !running(automation)) act(automation.id, { action: 'seen' }).catch(() => {});
	});

	const reveal = (node: HTMLElement) => node.scrollIntoView({ block: 'nearest' });

	let expanded = $state(untrack(() => occurrence !== undefined && !!automation.latest && occurrence !== automation.latest.id && !stuck.has(occurrence)));
	let past = $state.raw<{ items: Past[]; next?: string }>();
	const older = $derived(past?.items.filter(({ id }) => id < automation.latest!.id && !stuck.has(id)) ?? []);

	async function load(cursor?: string) {
		try {
			const page = await history(automation.id, cursor);
			past = { items: [...(cursor ? past!.items : []), ...page.items], next: page.next };
		} catch (caught) {
			error = (caught as Error).message;
		}
	}

	const latest = $derived(automation.latest?.id);
	$effect(() => {
		if (expanded && latest !== undefined) untrack(() => void load());
	});
</script>

{#snippet values(given: Record<string, unknown>)}
	{#each Object.entries(given) as [name, value] (name)}<div><code>{name}: {JSON.stringify(value)}</code></div>{/each}
{/snippet}

{#snippet tools(names: string[], calls: Call[])}
	{#each names as name, index (name)}
		{@const { tool, name: server, arguments: given } = calls[index]}
		<div><code>{name}</code> is <code>{tool}</code> of {server}</div>
		<div class="given">{@render values(given)}</div>
	{/each}
{/snippet}

{#snippet pinned({ path, digest }: Pinned)}
	<div title="SHA-256 {digest}"><code>{path}</code> · <code>{digest.slice(0, 12)}</code></div>
{/snippet}

<Card element="div" role="group" aria-labelledby="{id}-message">
	<div class="automation">
		<header>
			<span class="icon">{#if logic}<Function aria-hidden="true" />{:else if program}<TerminalWindow aria-hidden="true" />{:else if call}<Plugs aria-hidden="true" />{:else if analysis}<Newspaper aria-hidden="true" />{:else if prompt}<PaperPlaneTilt aria-hidden="true" />{:else}<Bell aria-hidden="true" />{/if}</span>
			<h4 id="{id}-message">{message}</h4>
			<span class={['status', automation.status]}><Badge tone="soft">{automation.latest?.nextAt ? 'Warned' : underWay ? 'Under way' : trigger.kind === 'event' && automation.status === 'scheduled' ? 'Watching' : statuses[automation.status]}</Badge></span>
		</header>
		{#if draft}
			<form onsubmit={save}>
				{#if draft.message !== undefined}
					<label for="{id}-draft">Message</label>
					<TextArea id="{id}-draft" bind:value={draft.message} rows={2} maxlength={500} required />
				{:else}
					<p>To change what it does, ask {automation.assistant ? nameOf(automation.assistant) : 'a Chat in this Project'}.</p>
				{/if}
				<Schedule {automation} bind:draft={draft.schedule} schedule={changed(draft.was, draft.schedule)} label={warning ? 'Warning time' : 'Time'} />
				<Destination label="Deliver to" automation={automation.id} current={report?.to} devices bind:quiet={() => draft!.quiet, (quiet) => (draft!.quiet = quiet)} bind:to={() => draft!.to, (to) => ((draft!.to = to), (draft!.aimed = true))} />
				{#if draft.to}
					<div class="push">
						<label for="{id}-push">Also notify my Devices</label>
						<Toggle id="{id}-push" bind:checked={() => draft!.push, (push) => ((draft!.push = push), (draft!.aimed = true))} />
					</div>
				{/if}
				{#if outdated}<InlineWarning role="alert">This Automation changed while you were editing. Discard your edit to review the new version.</InlineWarning>
				{:else if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
				<div class="actions">
					<Button type="submit" variant="primary" disabled={outdated || !!pending || draft.message?.trim() === ''} busy={pending === 'edit'}>Save and approve</Button>
					<Button type="button" variant="ghost" disabled={pending === 'edit'} onclick={() => ((draft = undefined), (error = undefined))}>Discard</Button>
				</div>
			</form>
		{:else}
			<dl>
				<dt>{warning ? 'Warns' : 'When'}</dt>
				<dd>
					{#if trigger.kind === 'once'}<time datetime={new Date(trigger.at).toISOString()}>{when(trigger.at, zone)}</time> <span class="zone">{zone}</span>
					{:else}{repeats(trigger)}{#if trigger.kind !== 'event'}{' '}<span class="zone">{zone}</span>{/if}{/if}
				</dd>
				{#if trigger.kind === 'weekly' || trigger.kind === 'interval'}
					{#if automation.status === 'proposed' && !stopped}
						<dt>Next</dt>
						<dd><Upcoming {automation} /></dd>
					{:else if automation.status === 'scheduled' && !held && automation.nextDue !== undefined}
						<dt>Next</dt>
						<dd><time datetime={new Date(automation.nextDue).toISOString()}>{when(automation.nextDue, zone)}</time></dd>
					{/if}
				{/if}
				{#if signing}
					<dt>Signs out</dt>
					<dd>{#if automation.signOutAt}<time datetime={new Date(automation.signOutAt).toISOString()}>{when(automation.signOutAt, zone)}</time> at the earliest, {/if}5 full minutes after the warning is on screen</dd>
				{/if}
				<dt>Does</dt>
				<dd>
					{#if logic}Evaluates the Python below within fixed limits, with no Agent. It reaches only the tools listed here{logic.actions.length ? ', and uses each at most once' : ''}.
						{#if report}Leaves what it tells you in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}.
						{:else if automation.delivery.kind === 'devices'}What it tells you arrives on your Devices.
						{:else}Keeps what it tells you here, unless something goes wrong.{/if}
					{:else if program}Runs a program on this Host, with no Agent.
						{#if report}Leaves what it prints in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}.
						{:else if automation.delivery.kind === 'devices'}Notifies you on your Devices of how it went.
						{:else}Keeps what it prints here, and tells you only if something goes wrong.{/if}
					{:else if call}Uses {calls.length === 1 ? 'one tool' : `${calls.length} tools`} of {call.name} from this Host, with no Agent.
						{#if report}Leaves its answer in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}.
						{:else if automation.delivery.kind === 'devices'}Notifies you on your Devices of how it went.
						{:else}Keeps its answer here, and tells you only if something goes wrong.{/if}
					{:else if analysis}Starts a new Chat to write a report, only if something changed since the last one that reached you. It can read and do nothing else.
						{#if report}Leaves it in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}.
						{:else}It arrives on your Devices.{/if}
					{:else if prompt?.to.kind === 'linked'}Sends {placeName(prompt.to)} this message on behalf of {nameOf(automation.assistant)} once its turn ends, unless you took that Chat over. {prompt.reopen ? 'Reopens the Chat if it’s closed.' : 'Not sent if the Chat is closed or its Agent isn’t running.'}
						{#if report}Notes it in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}.
						{:else if automation.delivery.kind === 'devices'}Notifies you on your Devices of how it went.
						{:else}Tells you only if something goes wrong.{/if}
					{:else if prompt}Sends {placeName(prompt.to)} this message as if you had, and its Agent acts on it. {prompt.reopen ? 'Starts that Agent if it isn’t running.' : 'Not sent if that Agent isn’t running.'}
						{#if report}Notes it in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}.
						{:else if automation.delivery.kind === 'devices'}Notifies you on your Devices of how it went.
						{:else}Tells you only if something goes wrong.{/if}
					{:else if report}Leaves this in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}. No Agent is prompted.{:else}Notifies you on your Devices{/if}
				</dd>
				{#if analysis}
					<dt>Instructions</dt>
					<dd class="words">{analysis.instructions}</dd>
					<dt>Reads</dt>
					<dd>{analysis.thread ? 'Conversations and files across this Project and its local worktrees' : analysis.project ? `Conversations and files of ${basename(analysis.project.path, hostInfo())} and its worktrees` : `Only what ${nameOf(automation.assistant)} may read`}</dd>
					<dt>Rig</dt>
					<dd>{analysis.rig ?? `${rig ? `${rig}, the` : 'The'} one ${nameOf(automation.assistant)} starts Threads on`}</dd>
					{#if automation.coveredUntil !== undefined}
						<dt>Reported</dt>
						<dd>Up to {when(automation.coveredUntil, zone)}</dd>
					{/if}
				{/if}
				{#if prompt}
					{#if prompt.to.checkout}
						<dt>Target</dt>
						<dd><code>{prompt.to.checkout.path}</code></dd>
					{/if}
					<dt>Message</dt>
					<dd class="words">{prompt.text}</dd>
				{/if}
				{#if call}
					{#if !warning}
						<dt>Tool</dt>
						<dd><code>{call.tool}</code></dd>
					{/if}
					{#if call.target}
						<dt>Acts on</dt>
						<dd>{call.arguments[call.target]}{#if warning}, and only the sign-in it warned{/if}</dd>
					{/if}
					{#each calls as { role, tool, arguments: given } (role)}
						<dt>{role ? roles[role] : 'With exactly'}</dt>
						<dd>
							{#if role}<div><code>{tool}</code></div>{/if}
							{@render values(given)}
							{#if !role && !Object.keys(given).length}No arguments{/if}
							{#if role && role !== 'find'}<div><code>login:</code> the sign-in it found</div>{/if}
						</dd>
					{/each}
				{/if}
				{#if logic}
					{#if logic.inputs.length}
						<dt>Reads</dt>
						<dd>{@render tools(logic.inputs, calls)}</dd>
					{/if}
					<dt>May use</dt>
					<dd>{@render tools(logic.actions, calls.slice(logic.inputs.length))}{#if !logic.actions.length}No tools{/if}</dd>
					<dt>Remembers</dt>
					<dd>{#if automation.state == null}Nothing yet{:else}<code>{JSON.stringify(automation.state)}</code>{/if}</dd>
				{/if}
				{#if program}
					<dt>Program</dt>
					<dd>{@render pinned(program)}</dd>
					<dt>With exactly</dt>
					<dd>{#each program.arguments as argument, index (index)}<div><code>{argument}</code></div>{:else}No arguments{/each}</dd>
					{#if program.files.length}
						<dt>Files</dt>
						<dd>{#each program.files as file (file.path)}{@render pinned(file)}{/each}</dd>
					{/if}
					{#if Object.keys(program.requires).length}
						<dt>Needs</dt>
						<dd>{#each Object.entries(program.requires) as [name, needed] (name)}{@render pinned(needed)}{/each}</dd>
					{/if}
				{/if}
				{#each integrations as { integration, name, revision, digest, url, program } (integration)}
					<dt>{url ? 'Connects to' : 'Runs'}</dt>
					<dd title={program && `SHA-256 ${program.digest}`}><code>{url ?? program?.path}</code></dd>
					<dt>Integration</dt>
					<dd title="SHA-256 {digest}">{name}, revision {revision} · <code>{digest.slice(0, 12)}</code></dd>
				{/each}
				{#if project}
					<dt>Project</dt>
					<dd title={project.path}>{basename(project.path, hostInfo())}</dd>
				{/if}
				{#if !settled}
					<dt>{signing ? 'Expires' : 'If late'}</dt>
					<dd>{#if signing}{automation.expiresAt !== undefined ? when(automation.expiresAt, zone) : `${span(automation.grace / 60_000 + 5)} after it was due`}, after which it signs nobody out{:else}{late}{/if}</dd>
				{/if}
				<dt>Approval</dt>
				<dd>
					{#if automation.approvedAt !== undefined}Revision {automation.revision}, {when(automation.approvedAt, zone)}
					{:else if settled}Never approved
					{:else if works}Nothing runs until you approve exactly {logic ? 'this Python and these tools' : program ? 'this program' : warning ? 'these calls' : analysis ? 'these instructions' : prompt ? 'this message' : 'this call'}
					{:else}Nothing is sent until you approve{automation.revision > 1 ? ' this change' : ''}{/if}
				</dd>
			</dl>
			{#if logic}<Source label="Python of {message}" code={logic.code} path="automation.py" />{/if}
			{#if program && !settled}<InlineWarning>This Host program runs with your account’s full access, outside the limits of Logic.</InlineWarning>{/if}
			{#each undelivered as incident (incident.occurrence.id)}
				<div {@attach incident.occurrence.id === occurrence && reveal}><Held {incident} automation={automation.id} {zone} current={automation.revision} calls={works} /></div>
			{/each}
			{#if automation.latest && !stuck.has(automation.latest.id) && (expanded || !covered)}
				<Occurrence occurrence={automation.latest} {zone} current={automation.revision} calls={works} />
			{/if}
			{#if expanded && older.length}
				<ol aria-label="Earlier occurrences">
					{#each older as past (past.id)}<li {@attach past.id === occurrence && reveal}><Occurrence occurrence={past} {zone} current={automation.revision} calls={works} /></li>{/each}
				</ol>
			{/if}
			{#if automation.held && !settled}
				<InlineWarning>{automation.held} {stopped ? 'Your approval ended, so nothing runs until you review it again.' + (signing && trigger.kind === 'once' ? ' You can give the warning alone, or sign them out yourself.' : '') : 'Paused until you resume it.'}</InlineWarning>
			{/if}
			{#if held && !settled}<InlineWarning>All Automations are paused on this Host.</InlineWarning>{/if}
			{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
			<div class="actions">
				{#if stopped}
					<Button variant="primary" disabled={!!pending} busy={pending === 'rebind'} onclick={control('rebind')}>Review current version</Button>
					{#if signing && trigger.kind === 'once'}<Button disabled={!!pending || held || running(automation)} busy={pending === 'warn'} onclick={control('warn')}>Only warn, now</Button>{/if}
				{:else if automation.status === 'proposed'}
					<Button variant="primary" disabled={!!pending} busy={pending === 'approve'} onclick={control('approve')}>Approve</Button>
				{:else if automation.status === 'paused'}
					<Button disabled={!!pending} onclick={control('resume')}>Resume</Button>
				{:else if automation.status === 'scheduled' && !underWay}
					<Button disabled={!!pending} onclick={control('pause')}>Pause</Button>
				{/if}
				{#if !settled}
					{#if signing && trigger.kind === 'once' && automation.status !== 'proposed'}
						<Menu items={extensions}>
							{#snippet trigger(props)}<Button {...props} disabled={!!pending} busy={pending === 'edit'}>Extend</Button>{/snippet}
						</Menu>
					{/if}
					{#if !stopped}<Button disabled={!!pending} onclick={edit}>Edit</Button>{/if}
					{#if automation.status !== 'proposed'}<Button disabled={!!pending || held || running(automation)} onclick={control('run')}>Run now</Button>{/if}
					{#if works && automation.status !== 'proposed'}<Button variant="ghost" disabled={!!pending} onclick={control('revoke')}>Revoke approval</Button>{/if}
					<Button variant="ghost" tone="danger" disabled={!!pending} onclick={control('cancel')}>Cancel</Button>
				{/if}
				{#if expanded && past?.next}<Button variant="ghost" onclick={() => load(past!.next)}>Show more</Button>{/if}
				{#if automation.occurrences > 1}<Button variant="ghost" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>{expanded ? 'Hide history' : 'History'}</Button>{/if}
				{#if integrations.length === 1}<Button variant="ghost" onclick={() => ((automationsView.open = false), openIntegrations(automation.assistant, integrations[0].integration))}>Integration</Button>{/if}
				{#if inChat}<span class="all"><Button variant="ghost" onclick={() => openAutomations(automation.id)}>All Automations</Button></span>{/if}
			</div>
		{/if}
	</div>
</Card>

<style>
	.automation,
	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
	}

	form {
		gap: var(--space-2);
	}

	header {
		display: flex;
		align-items: flex-start;
		gap: var(--space-2);
	}

	.status {
		flex: none;
		color: var(--muted-fg);
	}

	.proposed {
		color: var(--status-waiting);
	}

	.scheduled {
		color: var(--status-working);
	}

	.icon {
		display: inline-flex;
		flex: none;
		align-items: center;
		height: 1lh;
		color: var(--muted-fg);
	}

	h4 {
		flex: 1;
		min-width: 0;
		margin: 0;
		font-size: inherit;
		font-weight: 600;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	dl {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: var(--space-1) var(--space-4);
		margin: 0;
	}

	dt,
	label,
	form p,
	.zone {
		color: var(--muted-fg);
	}

	dd {
		margin: 0;
		overflow-wrap: anywhere;
	}

	.words {
		white-space: pre-wrap;
	}

	.given {
		padding-left: var(--space-4);
	}

	p {
		margin: 0;
	}

	code {
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
	}

	ol {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		margin: 0;
		padding: var(--space-3) 0 0;
		border-top: var(--border-width) solid var(--border);
		list-style: none;
	}

	.push {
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

	.actions:empty {
		display: none;
	}

	.all {
		display: flex;
		margin-left: auto;
	}
</style>
