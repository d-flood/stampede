<script lang="ts">
	import { openAutomations, type Report } from '#lib/automations.svelte.ts';
	import Text from '#lib/chat/Text.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Bell from '~icons/ph/bell';
	import Newspaper from '~icons/ph/newspaper';

	let { report }: { report: Report } = $props();

	const at = $derived(new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(report.at));
</script>

<Card element="div" role="group" aria-label={report.title ?? 'Report from an Automation'}>
	<div class="report">
		<span class="icon">{#if report.title}<Newspaper aria-hidden="true" />{:else}<Bell aria-hidden="true" />{/if}</span>
		<div class="body">
			{#if report.title}
				<h3>{report.title}</h3>
				<Text item={{ kind: 'text', text: report.text, streaming: false, phase: 'final' }} unattended />
			{:else}
				<p>{report.text}</p>
			{/if}
			<footer>
				<span>From an Automation · <time datetime={new Date(report.at).toISOString()}>{at}</time> · Not sent to the Agent</span>
				<Button size="sm" onclick={() => openAutomations(report.automation, report.occurrence)}>Open Automation</Button>
			</footer>
		</div>
	</div>
</Card>

<style>
	.report {
		display: flex;
		gap: var(--space-2);
		min-width: 0;
		font-family: var(--font-ui);
		font-size: var(--font-size-md);
		line-height: 1.5;
	}

	.icon {
		display: inline-flex;
		flex: none;
		align-items: center;
		height: 1lh;
		color: var(--muted-fg);
	}

	.body {
		display: flex;
		flex: 1;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
	}

	h3 {
		margin: 0;
		font-size: inherit;
		font-weight: 600;
		overflow-wrap: anywhere;
	}

	p {
		margin: 0;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	footer {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-1) var(--space-3);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}
</style>
