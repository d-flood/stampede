<script lang="ts">
	import IconButton from '#lib/ui/IconButton.svelte';
	import Minus from '~icons/ph/minus';
	import Plus from '~icons/ph/plus';

	let { value, min = 1, max = Infinity, label, disabled = false, onchange }: { value: number; min?: number; max?: number; label: string; disabled?: boolean; onchange(value: number): void } = $props();
</script>

<span class="stepper" role="group" aria-label={label}>
	<IconButton type="button" label="Fewer" disabled={disabled || value <= min} onclick={() => onchange(value - 1)}><Minus /></IconButton>
	<output>{value}</output>
	<IconButton type="button" label="More" disabled={disabled || value >= max} onclick={() => onchange(value + 1)}><Plus /></IconButton>
</span>

<style>
	.stepper {
		display: inline-flex;
		flex: none;
		align-items: center;
	}

	output {
		min-width: 1.5em;
		color: var(--color-fg);
		font-family: var(--font-mono);
		text-align: center;
	}
</style>
