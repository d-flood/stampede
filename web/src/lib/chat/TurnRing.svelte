<script lang="ts">
	import { chatHost } from '#lib/chat/host-context.ts';
	import { brief } from '#lib/chat/brief.ts';
	import type { Status } from '#lib/device.svelte.ts';
	import { cubicOut } from 'svelte/easing';
	import { prefersReducedMotion } from 'svelte/motion';
	import { fade, fly } from 'svelte/transition';
	import ShellMark from '#lib/ui/ShellMark.svelte';
	import { WaitingMark } from '#lib/ui/spinners.ts';

	const host = chatHost();

	let { status, activity, shell }: { status: Status; activity?: string | null; shell?: string } = $props();

	const background = $derived(status === 'done' && !!shell);
	const label = $derived(brief(status === 'waiting' ? 'Waiting for your response' : background ? shell ?? '' : activity || 'Working…', host()));
	const rise = $derived({ y: prefersReducedMotion.current ? 0 : 4, duration: 200 });
	let phase = 0;

	function orbit(field: HTMLElement) {
		if (status === 'waiting' || prefersReducedMotion.current) return;
		const slow = background;
		const track = field.querySelector<SVGRectElement>('.track')!;
		const layers = field.querySelectorAll<SVGRectElement>('.comet rect');
		const light = field.querySelector<HTMLElement>('.label')!;
		let animations: Animation[] = [];

		const stop = () => {
			phase = animations[0]?.effect?.getComputedTiming().progress ?? phase;
			for (const animation of animations) animation.cancel();
			animations = [];
		};
		const observer = new ResizeObserver(([{ contentRect }]) => {
			stop();
			if (!contentRect.width) return;
			const length = track.getTotalLength();
			const duration = slow ? 8000 : Math.max(2800, Math.min(4000, length * 1000 / 410));
			const timing = { duration, iterations: Infinity, delay: -phase * duration };
			const center = contentRect.width / 2 - track.getPointAtLength(0).x;
			field.style.setProperty('--path', `${length}px`);

			for (const layer of layers) {
				animations.push(layer.animate({ strokeDashoffset: ['var(--start)', 'calc(var(--start) - var(--path))'] }, timing));
			}
			// Start before the top-left bend so the shimmer clears even a full-width label between laps.
			const position = (distance: number) => `calc(50% + ${distance - center}px - var(--runup)) 50%`;
			animations.push(light.animate({ maskPosition: [position(0), position(length)] }, timing));
		});
		observer.observe(field);
		return () => {
			observer.disconnect();
			stop();
		};
	}

	function finish() {
		const still = prefersReducedMotion.current;
		return {
			duration: 1400,
			css: (_: number, u: number) => `visibility: visible; opacity: ${Math.min(1, u * 7, (1 - u) * 2.5)}; stroke-dashoffset: ${still ? 0 : 1 - cubicOut(Math.min(1, u * 4))}`
		};
	}
</script>

{#snippet caption()}
	{#key label}
		<span class="caption" in:fly={rise}>
			{#if background}<ShellMark />{/if}
			<span class="text">{label}</span>
			{#if background}<span class="after">· resumes after</span>{/if}
		</span>
	{/key}
{/snippet}

{#if status !== 'done' || background}
	<div class="turn" class:waiting={status === 'waiting'} class:background {@attach orbit}>
		<svg class="ring" aria-hidden="true">
			<rect class="track" out:fade />
			<rect class="halo" out:fade />
			<g class="comet" out:fade>
				<rect class="tail" />
				<rect class="body" />
				<rect class="glow" />
				<rect class="head" />
			</g>
			<rect class="done" out:finish />
		</svg>
		<span class="legend" role="status" aria-label="Current activity" in:fly={rise} out:fade={{ duration: 150 }}>
			{#if status === 'waiting'}<WaitingMark />{/if}
			{@render caption()}
			<span class="label" aria-hidden="true">{@render caption()}</span>
		</span>
		<span class="legend done" aria-hidden="true" out:finish>
			<svg viewBox="0 0 16 16" width="1.2em" height="1.2em" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
				<path d="M3 8 6.5 11.5 13 5" pathLength="1" stroke-dasharray="1" />
			</svg>
			Done
		</span>
	</div>
{/if}

<style>
	.turn {
		--tone: var(--status-working);
		--runup: calc(2 * var(--space-8));
		--head: var(--space-4);
		position: absolute;
		inset: 0;
		pointer-events: none;
		color: var(--tone);
	}

	.background { --tone: var(--status-background); }
	.waiting { --tone: var(--status-waiting); }
	.ring { position: absolute; inset: 0; width: 100%; height: 100%; overflow: visible; }
	rect { x: 0.5px; y: 0.5px; width: calc(100% - 1px); height: calc(100% - 1px); rx: calc(var(--radius-xl) - 0.5px); fill: none; stroke: currentColor; stroke-linecap: round; }
	.track { opacity: 0.4; transition: opacity var(--dur-med), stroke var(--dur-med); }
	.background .track { opacity: 0.3; }
	.waiting .track { opacity: 1; }
	.halo { stroke-width: 5; filter: blur(3px); opacity: 0; }
	.waiting .halo { animation: breathe calc(14 * var(--dur-med)) ease-in-out var(--pulse); }
	@keyframes breathe { 50% { opacity: 0.24; } }

	.comet rect {
		--start: calc(var(--dash) - var(--head) / 2 + var(--runup));
		stroke-dasharray: var(--dash) calc(var(--path) - var(--dash));
		stroke-dashoffset: var(--start);
	}

	.tail { --dash: calc(3 * var(--space-10)); stroke-width: 1.25; opacity: 0.22; }
	.body { --dash: calc(3 * var(--space-6)); stroke-width: 1.6; opacity: 0.55; }
	.glow { --dash: var(--space-6); stroke-width: 4; filter: blur(2px); opacity: 0.5; }
	.head { --dash: var(--head); stroke: color-mix(in oklab, var(--tone), var(--color-fg) 55%); stroke-width: 2.25; }
	.background .comet { opacity: 0.8; }
	.background .glow { display: none; }
	.background .head { stroke-width: 2; }

	.legend {
		position: absolute;
		top: calc(var(--border-width) / 2);
		left: 50%;
		z-index: 1;
		display: flex;
		align-items: center;
		gap: var(--space-1);
		max-width: calc(100% - 4 * var(--radius-xl));
		padding: 0 var(--space-4);
		translate: -50% -50%;
		font-size: var(--font-size-sm);
		line-height: 1.4;
		white-space: nowrap;
	}

	.legend :global(svg) { flex: none; }
	.legend::before {
		content: '';
		position: absolute;
		inset: 0;
		z-index: -1;
		background: linear-gradient(var(--color-bg) 50%, var(--card) 0);
		mask: linear-gradient(90deg, transparent, #000 var(--space-3), #000 calc(100% - var(--space-3)), transparent);
	}

	.caption, .label { display: flex; align-items: center; gap: var(--space-1); min-width: 0; }
	.text { overflow: hidden; text-overflow: ellipsis; }
	.legend > .caption .after { color: var(--muted-fg); }
	.label {
		position: absolute;
		inset: 0;
		padding: inherit;
		color: color-mix(in oklab, var(--tone), var(--color-fg) 90%);
		text-shadow: 0 0 var(--space-1) color-mix(in oklab, var(--tone) 60%, transparent);
		mask: linear-gradient(90deg, transparent, #000 50%, transparent 75%) -6em 50% / 6em 100% no-repeat;
	}

	.label::before { content: ''; position: absolute; inset-inline: 0; height: var(--border-width); background: var(--tone); opacity: 0.42; }
	.background .label { opacity: 0.78; text-shadow: none; }
	.waiting .comet, .waiting .label { display: none; }
	.done { color: var(--status-done); visibility: hidden; opacity: 0; }
	rect.done { stroke-width: 1.5; }

	@media (prefers-reduced-motion: reduce) {
		.comet, .label { display: none; }
		.turn .track { opacity: 1; }
	}
</style>
