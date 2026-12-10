<script lang="ts">
	import type { Made } from '#lib/snapshots.ts';
	import Button from '#lib/ui/Button.svelte';
	import AppWindow from '~icons/ph/app-window';

	let { artifacts, onartifact }: { artifacts: Made[]; onartifact(path: string): void } = $props();
</script>

<ul class="made" aria-label="Artifacts made in this turn">
	{#each artifacts as artifact (artifact.path)}
		<li class="artifact">
			<span class="icon"><AppWindow /></span>
			<span class="title"><span class="name">{artifact.title}</span> <span class="kind">artifact</span></span>
			<Button variant="link" aria-label={`Open ${artifact.title}`} onclick={() => onartifact(artifact.path)}>Open</Button>
		</li>
	{/each}
</ul>

<style>
	.made {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		margin: 0;
		padding: 0;
		list-style: none;
	}

	.artifact {
		display: flex;
		align-items: center;
		gap: var(--space-4);
		min-height: var(--target-min);
		padding: 0 var(--space-4);
		overflow: hidden;
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
		background: var(--surface-2);
		font-size: 0.92em;
	}

	.icon {
		display: inline-flex;
		flex: none;
		color: var(--muted-fg);
	}

	.title {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.kind {
		color: var(--muted-fg);
	}
</style>
