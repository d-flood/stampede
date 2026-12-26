<script lang="ts">
	import { assistantOfThread, chatDraft, settleDraft, type ChatDraft } from '#lib/assistants.svelte.ts';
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
	import NotePencil from '~icons/ph/note-pencil';

	let { thread, draftId, title, active = true, chats = [], onchat }: { thread?: string; draftId: string; title: string; active?: boolean; chats?: Chat[]; onchat?(chat: Chat): void } = $props();

	const id = $props.id();
	const statuses = { open: 'Draft', opened: 'Opened', cancelled: 'Cancelled', withdrawn: 'Withdrawn' } as const;

	let draft = $state.raw<ChatDraft>();
	let edited = $state<string>();
	let pending = $state<'open' | 'cancel'>();
	let entering = $state(false);
	let error = $state<string>();
	let chosen = $state<string>();
	const assistant = $derived(thread ? assistantOfThread(thread) : undefined);
	const targets = $derived(rigs().filter(({ agent }) => runsOn(agent)));
	const rig = $derived((targets.find(({ name }) => name === chosen) ?? targets.find(({ name }) => name === assistant?.defaultRig) ?? targets[0])?.name ?? '');
	const text = $derived(edited ?? draft?.text ?? '');
	const project = $derived(draft && basename(draft.path, hostInfo()));
	const chat = $derived(draft?.chatId ? chats.find(({ id, closing }) => id === draft!.chatId && !closing) : undefined);
	const changes = $derived(assistant?.drafted ?? 0);

	$effect(() => {
		void changes;
		if (!active) return;
		let stale = false;
		chatDraft(draftId).then((found) => !stale && ((draft = found), (error = undefined)), (caught: Error) => !stale && (error = caught.message));
		return () => (stale = true);
	});

	$effect(() => {
		if (!entering || !chat) return;
		entering = false;
		onchat?.(chat);
	});

	async function settle(action: 'open' | 'cancel') {
		if (pending) return;
		pending = action;
		error = undefined;
		try {
			draft = await settleDraft(draftId, action === 'open' ? { action, rig, text } : { action });
			entering = action === 'open' && draft.status === 'opened';
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			pending = undefined;
		}
	}
</script>

<Card element="div" role="group" aria-labelledby="{id}-title">
	<div class="draft">
		<header>
			<span class="icon"><NotePencil aria-hidden="true" /></span>
			<h4 id="{id}-title">{title}</h4>
			{#if draft}<span class={['status', draft.status]}><Badge tone="soft">{statuses[draft.status]}</Badge></span>{/if}
		</header>
		{#if draft?.status === 'open'}
			<p>For a new Chat in <strong title={draft.path}>{project}</strong>. Nothing has started: it opens in that Chat’s Composer, and you send it.</p>
			<label for="{id}-text">Message</label>
			<TextArea id="{id}-text" bind:value={() => text, (value) => (edited = value)} rows={6} maxlength={20_000} readonly={!!pending} />
			<label for="{id}-rig">Rig</label>
			<Select id="{id}-rig" bind:value={() => rig, (value) => (chosen = value)} disabled={!!pending}>
				{#each targets as { name, agent } (name)}
					<option value={name}>{name} · {agentNames[agent]}</option>
				{/each}
			</Select>
		{:else if draft?.status === 'opened'}
			<p>{chat ? 'Opened' : 'It was opened'} as a Chat in <strong title={draft.path}>{project}</strong>{chat ? '.' : ', which has since closed.'}</p>
		{:else if draft?.status === 'cancelled'}
			<p>You cancelled this draft. Nothing started in <strong title={draft.path}>{project}</strong>.</p>
		{:else if draft}
			<p>Withdrawn when you excluded a Project from Home. Nothing started.</p>
		{:else if !error}
			<Loading label="Loading draft…" />
		{/if}
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
		{#if draft?.status === 'open'}
			<div class="actions">
				<Button variant="primary" disabled={!!pending || !rig || !text.trim()} busy={pending === 'open'} onclick={() => settle('open')}>Open in {project}</Button>
				<Button variant="ghost" tone="danger" disabled={!!pending} onclick={() => settle('cancel')}>Cancel</Button>
			</div>
		{:else if chat && onchat}
			<div class="actions"><Button onclick={() => onchat(chat)}>Go to Chat</Button></div>
		{/if}
	</div>
</Card>

<style>
	.draft {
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

	.open {
		color: var(--status-waiting);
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

	label {
		margin-top: var(--space-1);
		color: var(--muted-fg);
	}

	.draft > :global(textarea) {
		max-height: 40vh;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
		margin-top: var(--space-1);
	}
</style>
