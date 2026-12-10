<script lang="ts">
	let { frame, doc, version, onerror }: { frame?: HTMLIFrameElement; doc?: string; version?: number; onerror?: (message: string) => void } = $props();
	let failure = $state<{ doc?: string; message: string }>();
	const message = $derived(failure && failure.doc === doc ? failure.message : undefined);

	function failed(event: MessageEvent) {
		if (event.source !== frame?.contentWindow || event.data?.type !== 'stampede-script-error' || typeof event.data.message !== 'string' || event.data.version !== version) return;
		// Later errors usually follow from the first.
		if (!failure || failure.doc !== doc) {
			failure = { doc, message: event.data.message };
			onerror?.(event.data.message);
		}
	}
</script>

<svelte:window onmessage={failed} />

{#if message}<p role="alert"><strong>Script error</strong> {message}</p>{/if}

<style>
	p {
		flex: none;
		margin: 0;
		padding: var(--space-2) var(--inset, var(--space-4));
		background: color-mix(in srgb, var(--ansi-1) 7%, var(--color-bg));
		color: var(--muted-fg);
		font-family: var(--font-ui);
		font-size: 0.92em;
		overflow-wrap: anywhere;
	}

	strong {
		margin-right: var(--space-1);
		color: var(--ansi-1);
		font-weight: 600;
	}
</style>
