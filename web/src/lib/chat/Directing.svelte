<script lang="ts">
	import { directLinked, type Linked } from '#lib/assistants.svelte.ts';
	import type { Chat } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';

	let { name, linked, chat, disabled = false, showName = true, onstop }: { name: string; showName?: boolean; linked: Linked; chat?: Chat; disabled?: boolean; /** Stops the turn under way. */ onstop?(): void } = $props();

	const taken = $derived(linked.direction === 'user');
	let busy = $state(false);
	let error = $state<string>();

	async function direct() {
		busy = true;
		error = undefined;
		try {
			await directLinked(linked.id, taken ? 'assistant' : 'user');
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<div class="directing" role="group" aria-label="Who directs this Chat">
	{#if error || taken || showName}
		<span aria-live="polite" class:clipped={!error && !taken}>{#if error}{error}{:else if !taken}Directed by {name}{:else if onstop && chat?.status === 'working'}You direct this Chat. Its turn is still running.{:else}You direct this Chat{/if}</span>
	{/if}
	{#if taken && onstop && chat?.status === 'working'}<Button {disabled} onclick={onstop}>Stop</Button>{/if}
	<Button title={taken ? `Let ${name} send this Chat instructions again` : `${name} can’t send this Chat anything until you hand it back`} disabled={disabled || busy} {busy} onclick={direct}>{taken ? 'Hand back' : 'Take over'}</Button>
</div>

<style>
	.directing {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
		min-width: 0;
		color: var(--muted-fg);
	}

	span {
		overflow-wrap: anywhere;
	}

	.clipped {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
