<script lang="ts">
	import { linkedChat, linkedStatus, type Linked } from '#lib/assistants.svelte.ts';
	import type { Chat } from '#lib/device.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import CaretDown from '~icons/ph/caret-down';

	let { linked, chats, onchat, onsource }: { linked: Linked[]; chats: Chat[]; onchat(chat: Chat): void; onsource?(id: string): void } = $props();

	const rows = $derived(linked.map((linked) => {
		const chat = linked.state === 'started' ? linkedChat(linked, chats) : undefined;
		return { linked, chat, status: linkedStatus(linked, chat) };
	}).reverse());
	const summary = $derived(['Working', 'Waiting for you', 'Queued', 'On hold'].flatMap((label) => {
		const count = rows.filter(({ status }) => status.label === label).length;
		return count ? `${count} ${label.toLowerCase()}` : [];
	}).join(', '));

	function go({ linked, chat }: (typeof rows)[number]) {
		if (chat) onchat(chat);
		else if (linked.source) onsource?.(linked.source);
	}
</script>

<Menu items={rows.map((row) => ({ label: row.linked.title, hint: row.status.label, disabled: row.linked.state !== 'started' || !(row.chat || (onsource && row.linked.source)), onselect: () => go(row) }))}>
	{#snippet trigger(props)}
		<Button {...props}>Linked Chats · {summary || linked.length}<CaretDown aria-hidden="true" /></Button>
	{/snippet}
</Menu>
