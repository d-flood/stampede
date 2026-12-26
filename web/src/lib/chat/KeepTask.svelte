<script lang="ts">
	import { assistantOfThread, assistants, nameOf } from '#lib/assistants.svelte.ts';
	import { automations, when } from '#lib/automations.svelte.ts';
	import AutomationItem from '#lib/automations/AutomationItem.svelte';
	import { repeats } from '#lib/automations/schedule.ts';
	import { keepCopy, keptAs, type CopyTask, type Kept } from '#lib/chat/copies.ts';
	import LinkedChat from '#lib/chat/LinkedChat.svelte';
	import { agentNames, rigs, runsOn } from '#lib/config.svelte.ts';
	import type { Chat } from '#lib/device.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename } from '#lib/paths.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Select from '#lib/ui/Select.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import BookmarkSimple from '~icons/ph/bookmark-simple';

	/** Shows all that would last of a task from a Temporary Thread, and keeps it only if the user says so. */
	let { copyId, task, thread, active = true, chats = [], onchat, onsource }: { copyId: string; task: CopyTask; /** The Temporary Thread. */ thread?: string; active?: boolean; chats?: Chat[]; onchat?(chat: Chat): void; onsource?(id: string): void } = $props();

	const id = $props.id();
	let kept = $state.raw<Kept | null>();
	let edited = $state<{ title?: string; text?: string; rig?: string; thread?: string }>({});
	let declined = $state(false);
	let busy = $state(false);
	let error = $state<string>();

	const assistant = $derived(thread ? assistantOfThread(thread) : undefined);
	const linked = $derived(task.kind === 'linked' ? task.task : undefined);
	const project = $derived(task.kind === 'linked' ? basename(task.path, hostInfo()) : '');
	const title = $derived(edited.title ?? linked?.title ?? '');
	const text = $derived(edited.text ?? (task.kind === 'reminder' ? task.message : task.task.text));
	const targets = $derived(rigs().filter(({ agent }) => runsOn(agent)));
	const rig = $derived(targets.find(({ name }) => name === (edited.rig ?? linked?.rig))?.name ?? '');
	/** The model and effort belong to the Rig they were offered with. */
	const settings = $derived(linked && rig === linked.rig ? { model: linked.model, effort: linked.effort } : {});
	const threads = $derived(assistant?.threads.filter(({ temporary, target }) => !temporary && !target?.lost && (!linked || !target || target.project === linked.project)) ?? []);
	const destination = $derived(threads.find(({ id }) => id === edited.thread)?.id ?? (linked ? threads[0]?.id : undefined));
	const settled = $derived(!!kept);
	const complete = $derived(!!text.trim() && (!linked || (!!title.trim() && !!rig && !!destination)));

	$effect(() => {
		void automations();
		void assistants();
		if (!active || settled) return;
		let stale = false;
		keptAs(copyId).then((found) => !stale && (kept = found), (caught: Error) => !stale && (error = caught.message));
		return () => (stale = true);
	});

	async function keep() {
		busy = true;
		error = undefined;
		try {
			kept = await keepCopy(copyId, assistant!.id, destination ?? null, task.kind === 'reminder' ? { ...task, message: text } : { ...task, task: { project: task.task.project, title, text, rig, ...settings } });
		} catch (caught) {
			error = (caught as Error).message;
			kept = await keptAs(copyId).catch(() => null);
		} finally {
			busy = false;
		}
	}
</script>

{#if kept && 'reminder' in kept}
	<AutomationItem id={kept.reminder} message={text} {active} inChat />
{:else if kept}
	<LinkedChat linkedId={kept.linked} {title} {active} {chats} {onchat} {onsource} />
{:else}
	<Card element="div" role="group" aria-labelledby="{id}-title">
		<div class="keep">
			<header>
				<span class="icon"><BookmarkSimple aria-hidden="true" /></span>
				<h4 id="{id}-title">{linked ? `Start a Linked Chat in ${project}?` : 'Keep a reminder?'}</h4>
				{#if kept === null}<span class="status"><Badge tone="soft">Not kept</Badge></span>{/if}
			</header>
			{#if kept === undefined}
				{#if !error}<Loading label="Loading…" />{/if}
			{:else if !assistant}
				<p>Nothing was kept. Its Thread is no longer open to keep it from.</p>
			{:else if declined}
				<p>Nothing was kept or started.</p>
				<div class="actions"><Button onclick={() => (declined = false)}>Review again</Button></div>
			{:else}
				<p>This Thread is temporary. Only what you see here outlasts it, with nothing that leads back. {linked ? '' : 'The reminder still needs your approval before it’s scheduled.'}</p>
				{#if linked}
					<label for="{id}-name">Title</label>
					<TextField id="{id}-name" bind:value={() => title, (value) => (edited.title = value)} maxlength={80} readonly={busy} />
				{/if}
				<label for="{id}-text">{linked ? 'Opening message' : 'Message'}</label>
				<TextArea id="{id}-text" bind:value={() => text, (value) => (edited.text = value)} rows={linked ? 6 : 2} maxlength={linked ? 20_000 : 500} readonly={busy} />
				{#if task.kind === 'reminder'}
					<p>{task.trigger.kind === 'once' ? when(task.trigger.at, task.trigger.zone) : `${repeats(task.trigger)} · ${task.trigger.zone}`}</p>
				{:else}
					<label for="{id}-rig">Rig</label>
					<Select id="{id}-rig" bind:value={() => rig, (value) => (edited.rig = value)} disabled={busy}>
						{#if !rig}<option disabled value="">Choose a Rig</option>{/if}
						{#each targets as { name, agent } (name)}
							<option value={name}>{[name, agentNames[agent], ...(name === task.task.rig ? [task.task.model, task.task.effort] : [])].filter(Boolean).join(' · ')}</option>
						{/each}
					</Select>
				{/if}
				<label for="{id}-thread">{linked ? 'Keep it with' : 'Send it to'}</label>
				<Select id="{id}-thread" bind:value={() => destination ?? '', (value) => (edited.thread = value)} disabled={busy || (!!linked && !threads.length)}>
					{#if !linked}<option value="">My Devices</option>{:else if !threads.length}<option value="">No Thread to keep it with</option>{/if}
					<optgroup label="{nameOf(assistant.id)}’s Threads">
						{#each threads as { id, title } (id)}<option value={id}>{title}</option>{/each}
					</optgroup>
				</Select>
				{#if linked && !threads.length}<InlineWarning>Create an ordinary Thread that works in {project} first.</InlineWarning>{/if}
			{/if}
			{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
			{#if kept === null && assistant && !declined}
				<div class="actions">
					<Button variant="primary" disabled={busy || !complete} {busy} onclick={keep}>{linked ? `Start in ${project}` : 'Keep reminder'}</Button>
					<Button variant="ghost" disabled={busy} onclick={() => ((declined = true), (error = undefined))}>Don’t keep</Button>
				</div>
			{/if}
		</div>
	</Card>
{/if}

<style>
	.keep {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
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

	h4 {
		flex: 1;
		min-width: 0;
		margin: 0;
		font-size: inherit;
		font-weight: 600;
		overflow-wrap: anywhere;
	}

	.status {
		flex: none;
		color: var(--muted-fg);
	}

	p {
		margin: 0;
		color: var(--muted-fg);
		overflow-wrap: anywhere;
	}

	label {
		margin-top: var(--space-1);
		color: var(--muted-fg);
	}

	.keep > :global(textarea) {
		max-height: 40vh;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
		margin-top: var(--space-1);
	}
</style>
