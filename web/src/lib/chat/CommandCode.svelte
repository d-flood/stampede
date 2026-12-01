<script lang="ts">
	import CodeBlock from '#lib/chat/CodeBlock.svelte';
	import { formatCommand } from '#lib/chat/format-command.ts';

	let { code, powershell = false }: { code: string; powershell?: boolean } = $props();
	const formatted = $derived(powershell ? code : formatCommand(code));
</script>

<div class="command-code">
	<CodeBlock {code} {formatted} path={powershell ? 'command.ps1' : 'command.sh'} />
</div>

<style>
	.command-code {
		min-width: 0;
	}
</style>
