<script lang="ts">
	type Props = {
		label: string;
		/** The id of the panel it resizes. */
		controls: string;
		size: number;
		minimum: number;
		maximum: number;
		/** The edge of the panel it sits on. */
		edge?: 'left' | 'right';
		/** Centers on the edge instead of in the gutter beyond it. */
		flush?: boolean;
		dragging?: boolean;
		onresize(size: number): void;
	};

	let { label, controls, size, minimum, maximum, edge = 'right', flush = false, dragging = $bindable(false), onresize }: Props = $props();

	let start = { x: 0, size: 0 };
	const direction = $derived(edge === 'right' ? 1 : -1);

	function resize(value: number) {
		onresize(Math.min(maximum, Math.max(minimum, value)));
	}

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'ArrowLeft') resize(size - 16 * direction);
		else if (event.key === 'ArrowRight') resize(size + 16 * direction);
		else if (event.key === 'Home') resize(minimum);
		else if (event.key === 'End') resize(maximum);
		else return;
		event.preventDefault();
	}
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focusable separators support keyboard resizing.) -->
<div
	class={['resizer', edge, { flush, dragging }]}
	role="separator"
	aria-label={label}
	aria-controls={controls}
	aria-orientation="vertical"
	aria-valuemin={Math.round(minimum)}
	aria-valuemax={Math.round(maximum)}
	aria-valuenow={Math.round(size)}
	tabindex="0"
	{onkeydown}
	onpointerdown={(event) => {
		if (event.button !== 0) return;
		event.preventDefault();
		start = { x: event.clientX, size };
		dragging = true;
		event.currentTarget.setPointerCapture(event.pointerId);
	}}
	onpointermove={(event) => {
		if (dragging && event.currentTarget.hasPointerCapture(event.pointerId)) resize(start.size + (event.clientX - start.x) * direction);
	}}
	onpointerup={(event) => event.currentTarget.releasePointerCapture(event.pointerId)}
	onlostpointercapture={() => (dragging = false)}
></div>

<style>
	.resizer {
		--gap: var(--gutter);
		position: absolute;
		z-index: 1;
		inset-block: var(--radius-xl);
		width: calc(var(--gap) + var(--space-2));
		cursor: col-resize;
		touch-action: none;
		user-select: none;
	}

	.flush {
		--gap: 0px;
	}

	.right {
		right: calc(-1 * var(--gap) - var(--space-1));
	}

	.left {
		left: calc(-1 * var(--gap) - var(--space-1));
	}

	.resizer::after {
		content: '';
		position: absolute;
		inset: 0 calc(50% - 1px);
		border-radius: 1px;
	}

	.resizer:hover::after,
	.resizer:focus-visible::after,
	.dragging::after {
		background: var(--border-strong);
	}

	.resizer:focus-visible {
		outline: none;
	}
</style>
