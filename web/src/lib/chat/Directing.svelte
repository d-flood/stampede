<script lang="ts">
	import { directLinked, nameOf, type Assistant, type Linked } from '#lib/assistants.svelte.ts';
	import type { Chat } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';

	let { assistant, linked, chat, disabled = false, onstop }: { assistant: Assistant; linked: Linked; chat?: Chat; disabled?: boolean; /** Stops the turn under way. */ onstop?(): void } = $props();

	const taken = $derived(linked.direction === 'user');
	const name = $derived(nameOf(assistant.id));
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
	<span aria-live="polite">{#if error}{error}{:else if !taken}{name} directs this Chat{:else if onstop && chat?.status === 'working'}You direct this Chat. Its turn is still running.{:else}You direct this Chat{/if}</span>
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
</style>
