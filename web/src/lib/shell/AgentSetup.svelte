<script lang="ts">
	import type { Agent } from '#lib/config.svelte.ts';
	import type { SetupStep, ToolkitAgent } from '#lib/toolkit.svelte.ts';
	import WorkAgents from '#lib/shell/WorkAgents.svelte';

	let { agents, onsetup }: { agents: ToolkitAgent[]; onsetup?: (agent: Agent, step: SetupStep) => void } = $props();
</script>

<WorkAgents {agents} onterminal={onsetup} />
