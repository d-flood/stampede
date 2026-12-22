<script lang="ts">
	import User from '#lib/chat/User.svelte';
	import type { Unread } from '#lib/device.svelte.ts';
	import Loading from '#lib/ui/Loading.svelte';
	import { fade } from 'svelte/transition';

	let { host, unread, sent, agent }: { host: string | undefined; unread: Unread[]; /** How many messages the transcript already shows. */ sent: number; agent: string } = $props();
</script>

{#if unread.length}
	<div class="unread" class:following={sent > 0}>
		{#each unread as { text, images }, index (sent + index)}
			<div class="message">
				<User {host} item={{ kind: 'user', text, images: 0 }} first={sent + index === 0} index={-1} number={sent + index + 1} />
				{#if images}<span class="images">{images} image{images === 1 ? '' : 's'}</span>{/if}
			</div>
		{/each}
		<div class="waiting" in:fade|global={{ delay: 500, duration: 150 }}><Loading label="Waiting for {agent}…" /></div>
	</div>
{/if}

<style>
	.unread, .message {
		display: flex;
		flex-direction: column;
	}

	.unread {
		position: relative;
		gap: var(--turn-gap);
		/* Cancels the column's gap after the transcript, so a message stays put once the transcript has it. */
		margin-top: calc(-1 * var(--space-3));
	}

	.following { margin-top: calc(var(--turn-gap) - var(--space-3)); }

	.message { gap: var(--space-2); }

	.images {
		align-self: flex-end;
		color: var(--muted-fg);
	}

	/* Takes no space, so nothing moves when it goes. */
	.waiting {
		position: absolute;
		top: 100%;
		right: 0;
		padding-top: var(--space-2);
		font-family: var(--font-ui);
	}
</style>
