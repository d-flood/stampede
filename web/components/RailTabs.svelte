<script lang="ts">
	import type { Attention, ChatSummary, Device, Project } from '#lib/device.svelte.ts';
	import { labels } from '#lib/projects.ts';
	import AttentionList from '#lib/shell/AttentionList.svelte';
	import { tabKey } from '#lib/tabs.ts';
	import Tab from '#lib/ui/Tab.svelte';
	import type { ComponentProps, Snippet } from 'svelte';

	let { chats, items, rail, device, onattend, onpeek }: {
		rail?: ComponentProps<typeof AttentionList>['rail'];
		chats: ChatSummary[];
		items: Attention[];
		device: Device;
		onattend(): void;
		onpeek(): void;
	} = $props();

	const projects = [{ id: 'p', path: '/alpha' }, { id: 'q', path: '/beta' }];
</script>

{#snippet projectRow(project: Project | undefined, nested: Snippet<[string]>)}
	{#if project}<li>{@render nested(project.id)}</li>{/if}
{/snippet}

<Tab identity={tabKey('p', chats[0].id)} variant="agent" label={chats[0].rig} />
<AttentionList
	{rail} {items} {chats} {projects} {projectRow} labels={labels(projects)} tiles={new Map()} epics={{}}
	status={(chat) => chat.status} {device} transcript={() => []} {onattend} {onpeek}
/>
