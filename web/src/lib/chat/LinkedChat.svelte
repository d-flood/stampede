<script lang="ts">
	import { allowDirected, cancelLinked, discardDirected, linkedById, linkedChat, linkedOpening, linkedStatus, nameOf } from '#lib/assistants.svelte.ts';
	import type { Chat } from '#lib/device.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename } from '#lib/paths.ts';
	import Directing from '#lib/chat/Directing.svelte';
	import { activityLabel } from '#lib/chat/stampede-tools.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import LinkSimple from '~icons/ph/link-simple';

	let { linkedId, title, active = true, chats = [], onchat, onsource }: { linkedId: string; title: string; active?: boolean; chats?: Chat[]; onchat?(chat: Chat): void; onsource?(id: string): void } = $props();

	const id = $props.id();
	const found = $derived(linkedById(linkedId));
	const linked = $derived(found?.linked);
	const chat = $derived(linked?.state === 'started' ? linkedChat(linked, chats) : undefined);
	const status = $derived(linked && linkedStatus(linked, chat));
	const checkout = $derived(chat?.cwd ?? linked?.checkout);
	const settings = $derived(linked && [linked.rig, linked.model, linked.effort].filter(Boolean).join(' · '));
	const limit = $derived(found?.assistant.linkedLimit ?? 0);

	let opening = $state<string>();
	let shown = $state(false);
	let acting = $state(false);
	let error = $state<string>();

	async function toggle() {
		shown = !shown;
		if (!shown || opening !== undefined) return;
		error = undefined;
		try {
			opening = await linkedOpening(linkedId);
		} catch (caught) {
			shown = false;
			error = (caught as Error).message;
		}
	}

	async function act(action: Promise<void>) {
		acting = true;
		error = undefined;
		try {
			await action;
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			acting = false;
		}
	}
</script>

<Card element="div" role="group" aria-labelledby="{id}-title">
	<div class="linked">
		<header>
			<span class="icon"><LinkSimple aria-hidden="true" /></span>
			<h4 id="{id}-title">{title}</h4>
			{#if status}<span class={['status', status.tone]} role="status"><Badge tone="soft">{status.label}</Badge></span>{/if}
		</header>
		{#if linked}
			<p>In <strong title={linked.path}>{basename(linked.path, hostInfo())}</strong>{#if checkout && checkout !== linked.path}, now in <strong title={checkout}>{basename(checkout, hostInfo())}</strong>{/if} · {settings}</p>
			{#if linked.state === 'queued'}
				<p>{linked.problem ?? `Starts by itself once fewer than ${limit} of ${nameOf(found?.assistant.id)}’s Linked Chats are at work.`}</p>
			{:else if linked.state === 'withdrawn'}
				<p>Withdrawn when you excluded a Project from Home. Nothing started.</p>
			{:else if linked.state === 'cancelled'}
				<p>You cancelled it before it started.</p>
			{:else if linked.problem}
				<InlineWarning>{linked.problem}</InlineWarning>
			{:else if active && status?.tone === 'working' && chat?.activity}
				<p class="activity">{activityLabel(chat.activity)}</p>
			{/if}
			{#if !chat && linked.unfinished}<InlineWarning>{linked.unfinished}</InlineWarning>{/if}
			{#each linked.directions ?? [] as { id, from, text, state, problem } (id)}
				<div class="direction" role="group" aria-label={state === 'asking' ? 'Message to reopen it with' : 'Waiting message'}>
					<p>{state === 'asking' ? `${from} wants to reopen it and send:` : state === 'uncertain' ? `May have arrived from ${from}:` : `Queued from ${from}:`}</p>
					<div class="opening">{text}</div>
					{#if problem}<InlineWarning>{problem}</InlineWarning>{/if}
					<div class="actions">
						{#if state === 'asking'}<Button variant="primary" disabled={acting} onclick={() => act(allowDirected(linkedId, id))}>Reopen and send</Button>{/if}
						<Button variant={state === 'asking' ? 'ghost' : 'default'} disabled={acting} onclick={() => act(discardDirected(linkedId, id))}>{state === 'uncertain' ? 'Dismiss' : 'Discard'}</Button>
					</div>
				</div>
			{/each}
			{#if linked.state === 'started'}<Directing assistant={found!.assistant} {linked} {chat} />{/if}
			{#if shown && opening !== undefined}<div class="opening" role="group" aria-label="Opening message">{opening}</div>{/if}
			{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
			<div class="actions">
				{#if chat && onchat}
					<Button onclick={() => onchat(chat)}>Go to Chat</Button>
				{:else if linked.state === 'started' && linked.source && onsource}
					<Button onclick={() => onsource(linked.source!)}>Reopen Chat</Button>
				{:else if linked.state === 'queued'}
					<Button tone="danger" variant="ghost" busy={acting} disabled={acting} onclick={() => act(cancelLinked(linkedId))}>Cancel</Button>
				{/if}
				<Button variant="ghost" aria-expanded={shown} onclick={toggle}>{shown ? 'Hide opening message' : 'Opening message'}</Button>
			</div>
		{:else}
			<p>Its Thread was removed, or its Assistant is turned off.</p>
		{/if}
	</div>
</Card>

<style>
	.linked {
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

	.working {
		color: var(--status-working);
	}

	.waiting {
		color: var(--status-waiting);
	}

	.done {
		color: var(--status-done);
	}

	.failed {
		color: var(--ansi-1);
	}

	p {
		margin: 0;
		color: var(--muted-fg);
		overflow-wrap: anywhere;
	}

	strong {
		color: var(--color-fg);
		font-weight: 600;
	}

	.activity {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.direction {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
	}

	.opening {
		max-height: 40vh;
		padding: var(--space-2) var(--space-3);
		border-radius: var(--radius-md);
		background: var(--surface-2);
		overflow: auto;
		overflow-wrap: anywhere;
		white-space: pre-wrap;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
		margin-top: var(--space-1);
	}
</style>
