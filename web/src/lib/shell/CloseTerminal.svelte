<script lang="ts" module>
	export { running } from '#lib/shell/close-terminal.ts';
</script>

<script lang="ts">
	import type { Terminal } from '#lib/device.svelte.ts';
	import Stopping from '#lib/shell/Stopping.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';

	let { terminal = $bindable(), onclose }: { terminal?: Terminal; onclose: (terminal: Terminal) => void } = $props();
</script>

<Dialog
	bind:open={() => !!terminal, (open) => !open && (terminal = undefined)}
	title="Close Terminal?"
	description="Closing it stops these and everything they started."
>
	<Stopping items={(terminal?.running ?? []).map((label) => ({ kind: 'command', label }))} />
	{#snippet actions()}
		<Button onclick={() => (terminal = undefined)}>Cancel</Button>
		<Button variant="primary" onclick={() => terminal && onclose(terminal)}>Close</Button>
	{/snippet}
</Dialog>
