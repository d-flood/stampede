<script lang="ts">
	import { form } from '#lib/form.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ClockCounterClockwise from '~icons/ph/clock-counter-clockwise';

	let { onclick, compact = false }: { compact?: boolean; onclick(): void } = $props();

	function keepSide(event: FocusEvent) {
		event.stopPropagation();
	}
</script>

{#if compact || form() === 'phone'}
	<IconButton label="History" title="History" aria-haspopup="dialog" {onclick} onfocusin={keepSide}><ClockCounterClockwise /></IconButton>
{:else}
	<span class="trigger"><Button variant="ghost" size="sm" aria-haspopup="dialog" {onclick} onfocusin={keepSide}><ClockCounterClockwise />History</Button></span>
{/if}

<style>
	.trigger {
		display: inline-flex;
	}
</style>
