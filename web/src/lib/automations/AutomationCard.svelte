<script lang="ts">
	import { act, automations, history, messageOf, openAutomations, placeName, running, wall, when, type Action, type Automation, type Place, type Occurrence as Past } from '#lib/automations.svelte.ts';
	import Destination from '#lib/automations/Destination.svelte';
	import Held from '#lib/automations/Held.svelte';
	import Occurrence from '#lib/automations/Occurrence.svelte';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename } from '#lib/paths.ts';
	import { isDark } from '#lib/scheme.svelte.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import { untrack } from 'svelte';
	import Bell from '~icons/ph/bell';

	/** `inChat` links to the Automations view, which `viewing` says is what the user is looking at. */
	let { automation, inChat = false, viewing = false, occurrence }: { automation: Automation; inChat?: boolean; viewing?: boolean; /** The Occurrence the user came for. */ occurrence?: number } = $props();

	const id = $props.id();
	const statuses = { proposed: 'Needs approval', scheduled: 'Scheduled', paused: 'Paused', finished: 'Finished', cancelled: 'Cancelled' } as const;
	const { at, zone } = $derived(automation.trigger);
	const message = $derived(messageOf(automation));
	const settled = $derived(automation.status === 'finished' || automation.status === 'cancelled');
	const held = $derived(automations().paused);
	const report = $derived(automation.delivery.kind === 'report' ? automation.delivery : undefined);
	const undelivered = $derived(automation.undelivered ?? []);
	const stuck = $derived(new Set(undelivered.map(({ occurrence }) => occurrence.id)));
	/** The Occurrence that stands for the reports held up already says what became of the latest. */
	const covered = $derived(!!undelivered.length && !!automation.latest?.deliveries.some(({ to, outcome }) => to && outcome === 'failed'));

	let pending = $state<Action['action']>();
	let error = $state<string>();
	let draft = $state<{ revision: number; message: string; at: string; from: string; to?: Place; push: boolean; aimed: boolean }>();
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

	const control = (action: 'approve' | 'pause' | 'resume' | 'cancel' | 'run') => () => perform({ action, revision: automation.revision });

	function edit() {
		const from = wall(at, zone);
		error = undefined;
		draft = { revision: automation.revision, message, at: from, from, to: report?.to, push: report?.push ?? false, aimed: false };
	}

	function save(event: SubmitEvent) {
		event.preventDefault();
		if (!draft || outdated) return;
		void perform({ action: 'edit', revision: draft.revision, message: draft.message, at: draft.at === draft.from ? undefined : draft.at, delivery: draft.aimed ? { to: draft.to, push: !!draft.to && draft.push } : undefined });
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

<Card element="div" role="group" aria-labelledby="{id}-message">
	<div class="automation">
		<header>
			<span class="icon"><Bell aria-hidden="true" /></span>
			<h4 id="{id}-message">{message}</h4>
			<span class={['status', automation.status]}><Badge tone="soft">{statuses[automation.status]}</Badge></span>
		</header>
		{#if draft}
			<form onsubmit={save}>
				<label for="{id}-draft">Message</label>
				<TextArea id="{id}-draft" bind:value={draft.message} rows={2} maxlength={500} required />
				<label for="{id}-at">Time in {zone}</label>
				<TextField id="{id}-at" type="datetime-local" style="color-scheme: {isDark() ? 'dark' : 'light'}" bind:value={draft.at} required />
				<Destination label="Deliver to" automation={automation.id} current={report?.to} devices bind:to={() => draft!.to, (to) => ((draft!.to = to), (draft!.aimed = true))} />
				{#if draft.to}
					<div class="push">
						<label for="{id}-push">Also notify my Devices</label>
						<Toggle id="{id}-push" bind:checked={() => draft!.push, (push) => ((draft!.push = push), (draft!.aimed = true))} />
					</div>
				{/if}
				{#if outdated}<InlineWarning role="alert">This Automation changed while you were editing. Discard your edit to review the new version.</InlineWarning>
				{:else if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
				<div class="actions">
					<Button type="submit" variant="primary" disabled={outdated || !!pending || !draft.message.trim()} busy={pending === 'edit'}>Save and approve</Button>
					<Button type="button" variant="ghost" disabled={pending === 'edit'} onclick={() => ((draft = undefined), (error = undefined))}>Discard</Button>
				</div>
			</form>
		{:else}
			<dl>
				<dt>When</dt>
				<dd><time datetime={new Date(at).toISOString()}>{when(at, zone)}</time> <span class="zone">{zone}</span></dd>
				<dt>Does</dt>
				<dd>{#if report}Leaves this in {placeName(report.to)}{report.push ? ' and notifies your Devices' : ''}. No Agent is prompted.{:else}Notifies you on your Devices{/if}</dd>
				<dt>Project</dt>
				<dd title={automation.project.path}>{basename(automation.project.path, hostInfo())}</dd>
				{#if !settled}
					<dt>If late</dt>
					<dd>Still sends until {when(automation.expiresAt, zone)}</dd>
				{/if}
				<dt>Approval</dt>
				<dd>
					{#if automation.approvedAt !== undefined}Revision {automation.revision}, {when(automation.approvedAt, zone)}
					{:else if settled}Never approved
					{:else}Nothing is sent until you approve{automation.revision > 1 ? ' this change' : ''}{/if}
				</dd>
			</dl>
			{#each undelivered as incident (incident.occurrence.id)}
				<div {@attach incident.occurrence.id === occurrence && reveal}><Held {incident} automation={automation.id} {zone} current={automation.revision} /></div>
			{/each}
			{#if automation.latest && !stuck.has(automation.latest.id) && (expanded || !covered)}
				<Occurrence occurrence={automation.latest} {zone} current={automation.revision} />
			{/if}
			{#if expanded && older.length}
				<ol aria-label="Earlier occurrences">
					{#each older as past (past.id)}<li {@attach past.id === occurrence && reveal}><Occurrence occurrence={past} {zone} current={automation.revision} /></li>{/each}
				</ol>
			{/if}
			{#if held && !settled}<InlineWarning>All Automations are paused on this Host.</InlineWarning>{/if}
			{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
			<div class="actions">
				{#if automation.status === 'proposed'}
					<Button variant="primary" disabled={!!pending} busy={pending === 'approve'} onclick={control('approve')}>Approve</Button>
				{:else if automation.status === 'paused'}
					<Button disabled={!!pending} onclick={control('resume')}>Resume</Button>
				{:else if automation.status === 'scheduled'}
					<Button disabled={!!pending} onclick={control('pause')}>Pause</Button>
				{/if}
				{#if !settled}
					<Button disabled={!!pending} onclick={edit}>Edit</Button>
					{#if automation.status !== 'proposed'}<Button disabled={!!pending || held || running(automation)} onclick={control('run')}>Run now</Button>{/if}
					<Button variant="ghost" tone="danger" disabled={!!pending} onclick={control('cancel')}>Cancel</Button>
				{/if}
				{#if expanded && past?.next}<Button variant="ghost" onclick={() => load(past!.next)}>Show more</Button>{/if}
				{#if automation.occurrences > 1}<Button variant="ghost" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>{expanded ? 'Hide history' : 'History'}</Button>{/if}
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
	.zone {
		color: var(--muted-fg);
	}

	dd {
		margin: 0;
		overflow-wrap: anywhere;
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
