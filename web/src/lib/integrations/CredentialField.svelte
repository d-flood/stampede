<script lang="ts">
	import { ago } from '#lib/chat/sessions.ts';
	import { enter, type Credential } from '#lib/integrations.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import TextField from '#lib/ui/TextField.svelte';

	/** Takes one secret for one server straight to the Host, keeping nothing of it on this Device. */
	let { integrationId, revision, credential, recipient }: { integrationId: string; revision: number; credential: Credential; /** Who gets it, and how. */ recipient: string } = $props();

	const id = $props.id();
	let value = $state('');
	let replacing = $state(false);
	let busy = $state<'save' | 'delete'>();
	let error = $state<string>();
	const saved = $derived(!!credential.savedAt && !replacing);

	async function send(action: NonNullable<typeof busy>, secret?: string) {
		if (busy) return;
		busy = action;
		error = undefined;
		value = '';
		try {
			await enter(integrationId, revision, credential, secret);
			replacing = false;
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			busy = undefined;
		}
	}

	function save(event: SubmitEvent) {
		event.preventDefault();
		if (value.trim()) void send('save', value);
	}
</script>

<form onsubmit={save} autocomplete="off">
	<label id="{id}-name" for="{id}-value"><code>{credential.name}</code></label>
	<small id="{id}-recipient">{recipient}</small>
	{#if saved}
		<div class="row">
			<span>Saved {ago(credential.savedAt!)}</span>
			<Button type="button" disabled={!!busy} aria-describedby="{id}-name" onclick={() => (replacing = true)}>Replace</Button>
			<Button type="button" variant="ghost" tone="danger" disabled={!!busy} busy={busy === 'delete'} aria-describedby="{id}-name" onclick={() => send('delete')}>Delete</Button>
		</div>
	{:else}
		<div class="row">
			<div class="field"><TextField id="{id}-value" type="password" mono bind:value autocomplete="off" autocapitalize="off" spellcheck={false} disabled={!!busy} aria-describedby="{id}-recipient" /></div>
			<Button type="submit" variant="primary" disabled={!!busy || !value.trim()} busy={busy === 'save'}>Save</Button>
			{#if replacing}<Button type="button" variant="ghost" disabled={!!busy} onclick={() => ((replacing = false), (value = ''))}>Keep</Button>{/if}
		</div>
		{#if busy === 'save'}<small>If the Host asks to unlock its storage, answer there.</small>{/if}
	{/if}
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
</form>

<style>
	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.field {
		flex: 1 1 12rem;
		min-width: 0;
	}

	small,
	code {
		font-size: var(--font-size-sm);
	}

	small,
	span {
		color: var(--muted-fg);
	}

	code {
		font-family: var(--font-mono);
	}
</style>
