<script lang="ts" module>
	const clock = { hour: 'numeric', minute: '2-digit' } as const;
	const time = new Intl.DateTimeFormat(undefined, clock);
	const day = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', ...clock });
	const year = new Intl.DateTimeFormat(undefined, { year: 'numeric', month: 'short', day: 'numeric', ...clock });
	const full = new Intl.DateTimeFormat(undefined, { dateStyle: 'full', timeStyle: 'medium' });

	function brief(at: Date) {
		const now = new Date();
		if (at.toDateString() === now.toDateString()) return time.format(at);
		return (at.getFullYear() === now.getFullYear() ? day : year).format(at);
	}
</script>

<script lang="ts">
	let { at }: { at: number } = $props();

	const date = $derived(new Date(at));
</script>

<time datetime={date.toISOString()} title={full.format(date)}>{brief(date)}</time>

<style>
	time {
		display: block;
		color: var(--muted-fg);
		font-family: var(--font-ui);
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
		line-height: 1.25;
		transition: opacity var(--dur-med) var(--ease-out);
	}

	@starting-style {
		time { opacity: 0; }
	}
</style>
