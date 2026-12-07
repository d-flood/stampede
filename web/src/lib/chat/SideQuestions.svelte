<script lang="ts">
	import Text from '#lib/chat/Text.svelte';
	import type { SideProgress, SideQuestion } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import X from '~icons/ph/x';

	let { thread, progress, disabled, oncancel, ondismiss }: { thread: SideQuestion[]; progress?: SideProgress; disabled: boolean; oncancel(): void; ondismiss(): void } = $props();

	function latest(list: HTMLElement) {
		const last = thread.at(-1)?.state;
		if (last && list.lastElementChild instanceof HTMLElement) list.scrollTop = list.lastElementChild.offsetTop;
	}
</script>

{#if thread.length}
	<section class="card" aria-label="Side question">
		<header>
			<h2>Side question</h2>
			<IconButton label="Close Side question" title="Close and discard" {disabled} onclick={ondismiss}><X /></IconButton>
		</header>
		<ol {@attach latest}>
			{#each thread as side, index (index)}
				<li>
					<p class="question">{side.question}</p>
					{#if side.state === 'asking'}
						<div class="pending">
							<Loading label={progress === 'retrying' ? 'Retrying…' : 'Thinking…'} />
							<Button size="sm" {disabled} onclick={oncancel}>Cancel</Button>
						</div>
					{:else}
						{#if side.answer}<Text item={{ kind: 'text', text: side.answer, streaming: false, phase: 'final' }} />{/if}
						{#if side.notice}<p class="note">{side.notice}</p>{/if}
						{#if side.copy && side.state === 'answered'}<p class="note">From a copy of the conversation</p>{/if}
						{#if side.error}<p class="error">{side.error}</p>{/if}
						{#if side.state === 'cancelled'}<p class="note">Cancelled</p>{/if}
					{/if}
				</li>
			{/each}
		</ol>
	</section>
{/if}

<style>
	.card {
		display: flex;
		flex-direction: column;
		min-width: 0;
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
		background: var(--surface-1);
	}

	header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
		padding: var(--space-1) var(--space-1) var(--space-1) var(--space-4);
	}

	h2 {
		margin: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-weight: 600;
	}

	ol {
		position: relative;
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		max-height: 35dvh;
		margin: 0;
		padding: 0 var(--space-4) var(--space-3);
		overflow-y: auto;
		overscroll-behavior: contain;
		list-style: none;
	}

	li {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
	}

	li + li {
		padding-top: var(--space-3);
		border-top: var(--border-width) solid var(--border);
	}

	p {
		margin: 0;
		overflow-wrap: anywhere;
	}

	.question {
		font-family: var(--font-chat);
		font-size: var(--font-size-chat);
		font-weight: 600;
		white-space: pre-wrap;
	}

	.note {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.error {
		color: var(--ansi-1);
		font-size: var(--font-size-sm);
	}

	.pending {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-2);
	}
</style>
