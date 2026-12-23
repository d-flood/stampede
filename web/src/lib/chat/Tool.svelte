<script lang="ts">
	import { stampedeLabel } from '#lib/chat/stampede-tools.ts';
	import Code from '#lib/chat/Code.svelte';
	import CodeBlock from '#lib/chat/CodeBlock.svelte';
	import { formatJson } from '#lib/chat/format-json.ts';
	import type { ToolCall } from '#lib/device.svelte.ts';
	import Caret from '#lib/ui/Caret.svelte';

	let { call, active = false, open = $bindable(false) }: { call: ToolCall; active?: boolean; open?: boolean } = $props();
	const label = $derived(stampedeLabel(call, active));
	const formatted = $derived(open ? formatJson(call.detail) : undefined);
</script>

<details class="tool" bind:open>
	<summary>
		<Caret /><span class="name" class:description={!!label} title={label ?? call.name}>{#if call.status === 'failed'}Failed: {/if}{label ?? call.name}</span>
		{#if !open && !label}<span class="preview" title={call.detail}><Code code={call.detail} path="arguments.json" /></span>{/if}
	</summary>
	{#if open}<CodeBlock code={call.detail} formatted={formatted ?? call.detail} path={formatted === undefined ? 'arguments.txt' : 'arguments.json'} />{/if}
</details>

<style>
	.tool { min-width: 0; }

	summary {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		min-height: var(--target-min);
		list-style: none;
		cursor: pointer;
	}

	summary::-webkit-details-marker { display: none; }

	.name {
		min-width: 0;
		flex: 0 1 auto;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.description,
	details[open] .name { white-space: normal; overflow-wrap: anywhere; }

	.preview {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		color: var(--muted-fg);
		font-family: var(--font-mono);
	}
</style>
