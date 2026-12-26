<script lang="ts">
	import { nameOf } from '#lib/assistants.svelte.ts';
	import { ago } from '#lib/chat/sessions.ts';
	import { rigs } from '#lib/config.svelte.ts';
	import { consolidate, memoryView, type Consent, type Consolidation } from '#lib/memory.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Select from '#lib/ui/Select.svelte';
	import Stepper from '#lib/ui/Stepper.svelte';

	let { consolidation, onchange }: { consolidation: Consolidation; onchange(): Promise<void> } = $props();

	const id = $props.id();
	const who = $derived(nameOf(memoryView.assistant));
	const spans = { 1: '24 hours', 7: '7 days', 30: '30 days' };
	const outcomes = { learned: 'Learned', corrected: 'Corrected', suggested: 'Left for you to decide' };
	let draft = $state<Consent & { revision: number }>();
	let busy = $state<'allow' | 'pause' | 'resume' | 'off'>();
	let error = $state<string>();
	const on = $derived(consolidation.status !== 'off');
	const last = $derived(consolidation.last);
	const turns = (count: number) => (count === 1 ? '1 turn' : `${count} turns`);
	const messages = (count: number) => (count === 1 ? '1 message' : `${count} messages`);
	const at = (time: number) => new Intl.DateTimeFormat(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }).format(time);
	const waiting = $derived(consolidation.waiting === 1 ? '1 new message waits' : `${consolidation.waiting} new messages wait`);

	async function choose(action: NonNullable<typeof busy>) {
		if (busy) return;
		busy = action;
		error = undefined;
		try {
			await consolidate(memoryView.assistant, action === 'allow' ? { action, ...$state.snapshot(draft!) } : { action });
			draft = undefined;
		} catch (caught) {
			error = (caught as Error).message;
		}
		await onchange();
		busy = undefined;
	}

	function edit() {
		error = undefined;
		draft = { revision: consolidation.revision, rig: consolidation.rig ?? '', turns: consolidation.turns ?? 5, days: consolidation.days ?? 7 };
	}

	function save(event: SubmitEvent) {
		event.preventDefault();
		void choose('allow');
	}
</script>

<section aria-labelledby="{id}-title">
	<h3 id="{id}-title">Memory consolidation</h3>
	<p>{who} can also learn in the background from what you write to it. A pass sends your new messages in its Threads, and memories they may touch, to a Rig you choose. It never sends Temporary Threads, other Chats or anything from before you turn this on, and it can’t change {who}’s identity or permissions.</p>
	<Card element="div">
		<div class="card">
			<div class="status" role="status">
				{#if !on}<p>Off, so no pass ever starts</p>
				{:else}
					{#if consolidation.running}<p>A pass is running</p>
					{:else if consolidation.status === 'paused'}<p>Paused{consolidation.waiting ? `. ${waiting}` : ''}</p>
					{:else if consolidation.blocked}<InlineWarning>{consolidation.blocked}{consolidation.waiting ? ` ${waiting}.` : ''}</InlineWarning>
					{:else if consolidation.waiting}<p>{waiting}{consolidation.nextAt === consolidation.freeAt ? ' for a free turn' : `. The next pass can start ${at(consolidation.nextAt!)}`}</p>
					{:else}<p>On. Nothing new to learn from, so nothing runs</p>{/if}
					<small>{consolidation.used} of {turns(consolidation.turns!)} used in the last {spans[consolidation.days!]}, on {consolidation.rig}{consolidation.freeAt ? `. The next is free ${at(consolidation.freeAt)}` : ''}</small>
				{/if}
			</div>
			{#if last}
				<div class="last" role="group" aria-label="Last pass">
					{#if last.problem}<InlineWarning>{last.state === 'failed' ? 'The last pass failed. ' : ''}{last.problem}</InlineWarning>{/if}
					<small>Last pass {ago(last.at)} on {last.rig} · {last.spent ? `1 turn for ${messages(last.messages)}` : 'No turn used'}{last.spent ? ` · ${last.tokens ? `${(last.tokens.input + last.tokens.output).toLocaleString()} tokens` : 'its Agent didn’t report tokens'}` : ''}</small>
					{#if last.changes.length}
						<ul>
							{#each last.changes as { kind, memory, content }, index (index)}
								<li>{outcomes[kind]}{#if kind !== 'suggested'}: {#if content}{content} <Button variant="link" title="Show this memory" onclick={() => (memoryView.id = memory)}>Show</Button>{:else}undone, corrected or forgotten since{/if}{/if}</li>
							{/each}
						</ul>
					{:else if last.state === 'learned'}<p>It found nothing worth keeping</p>{/if}
				</div>
			{/if}
			{#if draft}
				<form onsubmit={save}>
					<label for="{id}-rig">Rig</label>
					<Select id="{id}-rig" bind:value={draft.rig} required disabled={!!busy}>
						<option value="" disabled>Choose a Rig</option>
						{#if draft.rig && !rigs().some(({ name }) => name === draft!.rig)}<option value={draft.rig} disabled>{draft.rig} (no longer configured)</option>{/if}
						{#each rigs() as { name, agent } (name)}<option value={name} disabled={agent === 'antigravity'}>{name}{agent === 'antigravity' ? ' (can’t be kept from acting)' : ''}</option>{/each}
					</Select>
					<span class="label" id="{id}-limit">At most</span>
					<div class="limit" role="group" aria-labelledby="{id}-limit">
						<Stepper label="Turns" value={draft.turns} max={50} disabled={!!busy} onchange={(turns) => (draft!.turns = turns)} />
						<span>{draft.turns === 1 ? 'turn' : 'turns'}</span>
						<Select aria-label="Period" bind:value={draft.days} disabled={!!busy}>
							{#each Object.entries(spans) as [days, span] (days)}<option value={Number(days)}>in any {span}</option>{/each}
						</Select>
					</div>
					<small>Each pass is one turn without tools, and none starts without new messages. This limit is yours alone. Turns also count toward your provider’s own usage, and how many tokens one takes depends on the Rig.</small>
					<div class="actions">
						<Button type="submit" variant="primary" disabled={!!busy || !draft.rig} busy={busy === 'allow'}>{on ? 'Save' : 'Turn on'}</Button>
						<Button type="button" variant="ghost" disabled={!!busy} onclick={() => ((draft = undefined), (error = undefined))}>Cancel</Button>
					</div>
				</form>
			{/if}
			{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
			{#if !draft}
				<div class="actions">
					{#if !on}<Button onclick={edit}>Choose a Rig and limit</Button>
					{:else}
						{#if consolidation.status === 'paused'}<Button disabled={!!busy} busy={busy === 'resume'} onclick={() => choose('resume')}>Resume</Button>
						{:else}
							{#if consolidation.held}<Button variant="primary" disabled={!!busy} busy={busy === 'resume'} onclick={() => choose('resume')}>Try again</Button>{/if}
							<Button disabled={!!busy} busy={busy === 'pause'} title="No new pass starts. One that is running may finish." onclick={() => choose('pause')}>Pause</Button>
						{/if}
						<Button disabled={!!busy} onclick={edit}>Change Rig or limit</Button>
						<Button disabled={!!busy} busy={busy === 'off'} title="Stops a running pass too. Memories stay." onclick={() => choose('off')}>Turn off</Button>
					{/if}
				</div>
			{/if}
		</div>
	</Card>
</section>

<style>
	section,
	.card,
	.status,
	.last,
	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		min-width: 0;
	}

	.status,
	.last {
		gap: var(--space-1);
	}

	form {
		gap: var(--space-2);
	}

	.card {
		font-family: var(--font-ui);
		line-height: 1.5;
	}

	h3,
	p {
		margin: 0;
	}

	h3 {
		font-size: var(--font-size-md);
	}

	p,
	small,
	label,
	.label {
		color: var(--muted-fg);
		line-height: 1.5;
	}

	.status p,
	.last p {
		color: var(--color-fg);
	}

	small {
		font-size: var(--font-size-sm);
		overflow-wrap: anywhere;
	}

	ul {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		margin: 0;
		padding: 0;
		list-style: none;
		overflow-wrap: anywhere;
	}

	.limit {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.limit > :global(.select) {
		flex: 1;
		min-width: 10em;
	}

	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
	}
</style>
