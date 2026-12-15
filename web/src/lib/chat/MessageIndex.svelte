<script lang="ts">
	import Highlight from '#lib/ui/Highlight.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import { Command } from 'bits-ui';
	import Check from '~icons/ph/check';

	let { messages, current, onselect }: { messages: { index: number; text: string }[]; current?: number; onselect(index: number, query: string): void } = $props();
	let query = $state('');
	const term = $derived(query.trim().replace(/\s+/g, ' '));
	const entries = $derived(messages.map(({ index, text }, position) => ({ index, number: position + 1, text: text.replace(/\s+/g, ' ') })));
	const results = $derived.by(() => {
		const needle = term.toLowerCase();
		return entries.flatMap(({ index, number, text }) => {
			const at = needle ? text.toLowerCase().indexOf(needle) : 0;
			if (at < 0) return [];
			const start = Math.max(0, at - 28);
			const offset = at - start;
			return [{ index, number, start, excerpt: text.slice(start, start + 240), offset }];
		});
	});
</script>

<div class="picker">
	<Command.Root value={current === undefined ? '' : String(current)} label="Your messages" shouldFilter={false} loop>
		<Command.Input value={query} placeholder="Search your messages" aria-label="Search your messages" autocomplete="off" spellcheck={false} enterkeyhint="go">
			{#snippet child({ props })}
				<TextField {...props} bind:value={query} search bare />
			{/snippet}
		</Command.Input>
		<Command.List>
			{#snippet child({ props })}
				<div {...props} class="list" style:--digits={String(messages.length).length}>
					<Command.Viewport>
						{#each results as { index, number, start, excerpt, offset } (index)}
							<Command.Item value={String(index)} onSelect={() => onselect(index, term)}>
								{#snippet child({ props })}
									<ListItem {...props} size="md">
										<span class="result">
											<span class="number">{number}.</span>
											<span class="excerpt">{#if start}…{/if}<Highlight text={excerpt} ranges={term ? [[offset, offset + term.length]] : []} /></span>
										</span>
										{#if index === current}<Check role="img" aria-label="Current message" />{/if}
									</ListItem>
								{/snippet}
							</Command.Item>
						{:else}
							<ListLabel element="p">No matching messages</ListLabel>
						{/each}
					</Command.Viewport>
				</div>
			{/snippet}
		</Command.List>
	</Command.Root>
</div>

<style>
	.picker, .picker :global([data-command-root]) {
		display: flex;
		flex-direction: column;
		min-height: 0;
	}

	.list {
		max-height: 50dvh;
		padding: var(--space-2);
		overflow-y: auto;
		overscroll-behavior: contain;
	}

	.result {
		flex: 1;
		display: flex;
		gap: var(--space-3);
		padding-block: var(--space-1);
	}

	.number {
		min-width: calc(var(--digits) * 1ch);
		text-align: end;
		color: var(--muted-fg);
		font-variant-numeric: tabular-nums;
	}

	.excerpt {
		flex: 1;
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 3;
		line-clamp: 3;
		overflow: hidden;
		overflow-wrap: anywhere;
	}
</style>
