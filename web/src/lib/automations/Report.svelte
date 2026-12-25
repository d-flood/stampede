<script lang="ts">
	import { openAutomations, type Report } from '#lib/automations.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Bell from '~icons/ph/bell';

	let { report }: { report: Report } = $props();

	const at = $derived(new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(report.at));
</script>

<Card element="div" role="group" aria-label="Report from an Automation">
	<div class="report">
		<span class="icon"><Bell aria-hidden="true" /></span>
		<div class="body">
			<p>{report.text}</p>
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
