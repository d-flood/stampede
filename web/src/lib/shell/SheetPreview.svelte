<script lang="ts">
	import Segmented from '#lib/ui/Segmented.svelte';
	import { untrack } from 'svelte';

	type Cell = string | number | boolean | Date | null;
	type Sheet = { name: string; rows: Cell[][] };

	const SHOWN = 1000;

	let { data, csv, onready, onerror }: { data: ArrayBuffer; csv: boolean; onready(): void; onerror(message: string): void } = $props();
	let sheets = $state.raw<Sheet[]>([]);
	let selected = $state(0);
	const sheet = $derived<Sheet | undefined>(sheets[selected]);
	const total = $derived(sheet?.rows.length ?? 0);
	const rows = $derived(sheet?.rows.slice(0, SHOWN) ?? []);
	const columns = $derived(rows.reduce((most, row) => Math.max(most, row.length), 0));

	$effect(() => {
		const bytes = data;
		const delimited = csv;
		let disposed = false;
		parse(bytes, delimited).then((parsed) => {
			if (disposed) return;
			sheets = parsed;
			selected = Math.max(0, Math.min(untrack(() => selected), parsed.length - 1));
			onready();
		}, () => {
			if (!disposed) onerror(delimited ? 'Unable to read this CSV file.' : 'Unable to read this Excel workbook.');
		});
		return () => {
			disposed = true;
		};
	});

	async function parse(bytes: ArrayBuffer, delimited: boolean): Promise<Sheet[]> {
		if (delimited) {
			const { default: Papa } = await import('papaparse');
			const { data, errors } = Papa.parse<string[]>(decode(bytes), { skipEmptyLines: true });
			const quote = errors.find(({ type }) => type === 'Quotes');
			if (quote) throw new Error(quote.message);
			return [{ name: 'CSV', rows: data }];
		}
		const { default: readXlsxFile } = await import('read-excel-file/browser');
		return (await readXlsxFile(bytes)).map(({ sheet, data }) => ({ name: sheet, rows: data }));
	}

	function decode(bytes: ArrayBuffer) {
		try {
			return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
		} catch {
			return new TextDecoder('windows-1252').decode(bytes);
		}
	}

	function text(cell: Cell): string {
		if (cell === null || cell === undefined) return '';
		if (typeof cell === 'number') return String(Number(cell.toPrecision(15)));
		if (typeof cell === 'boolean') return cell ? 'TRUE' : 'FALSE';
		if (cell instanceof Date) return isNaN(cell.getTime()) ? '' : cell.toISOString().replace(/T00:00:00\.000Z$|:\d\d\.\d{3}Z$/, '').replace('T', ' ');
		return String(cell);
	}

	function numeric(cell: Cell) {
		return typeof cell === 'number' || (typeof cell === 'string' && /^[-+]?[$€£¥]?\d[\d,]*(\.\d+)?%?$/.test(cell.trim()));
	}

	function letter(index: number) {
		let name = '';
		for (let n = index + 1; n > 0; n = Math.floor((n - 1) / 26)) name = String.fromCharCode(65 + ((n - 1) % 26)) + name;
		return name;
	}
</script>

<div class="preview">
	<div class="grid">
		{#if rows.length}
			<table>
				<thead>
					<tr>
						<th class="corner"></th>
						{#each { length: columns }, column}<th scope="col">{letter(column)}</th>{/each}
					</tr>
				</thead>
				<tbody>
					{#each rows as row, index}
						<tr>
							<th scope="row">{index + 1}</th>
							{#each { length: columns }, column}
								{@const cell = row[column] ?? null}
								<td class:numeric={numeric(cell)}>{text(cell)}</td>
							{/each}
						</tr>
					{/each}
				</tbody>
			</table>
		{:else if sheet}
			<p>This worksheet is empty.</p>
		{/if}
	</div>
	{#if sheets.length > 1 || total > SHOWN}
		<div class="footer">
			{#if sheets.length > 1}
				<Segmented aria-label="Worksheet" options={sheets.map(({ name }, index) => ({ value: index, label: name }))} bind:value={selected} />
			{/if}
			{#if total > SHOWN}
				<p role="status">Showing the first {SHOWN.toLocaleString()} of {total.toLocaleString()} rows</p>
			{/if}
		</div>
	{/if}
</div>

<style>
	.preview {
		display: flex;
		flex-direction: column;
		height: 100%;
	}

	.grid {
		flex: 1;
		min-height: 0;
		overflow: auto;
	}

	table {
		border-collapse: separate;
		border-spacing: 0;
		font-size: var(--font-size-sm);
		font-variant-numeric: tabular-nums;
	}

	th,
	td {
		max-width: calc(var(--measure) / 2);
		padding: var(--space-1) var(--space-2);
		border-right: var(--border-width) solid var(--border);
		border-bottom: var(--border-width) solid var(--border);
		overflow: hidden;
		text-align: start;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	th {
		position: sticky;
		background: var(--surface-1);
		color: var(--muted-fg);
		font-weight: normal;
	}

	thead th {
		top: 0;
		z-index: 1;
		text-align: center;
	}

	tbody th {
		left: 0;
		text-align: end;
	}

	.corner {
		left: 0;
		z-index: 2;
	}

	.numeric {
		text-align: end;
	}

	p {
		margin: 0;
		padding: var(--space-4);
		color: var(--muted-fg);
		text-align: center;
	}

	.footer {
		display: flex;
		flex: none;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
		min-height: var(--target-min);
		padding: 0 var(--space-3) 0 var(--space-1);
		border-top: var(--border-width) solid var(--border);
	}

	.footer p {
		flex: 1;
		padding: 0;
		font-size: var(--font-size-sm);
		text-align: end;
	}
</style>
