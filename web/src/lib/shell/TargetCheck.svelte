<script lang="ts">
	import { assistantFor, assistantOfThread, retarget, targets, threadOf, type Choice, type Thread } from '#lib/assistants.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename, shortenHome } from '#lib/paths.ts';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Select from '#lib/ui/Select.svelte';

	/** Settles which checkout a Thread acts in, when that isn't the Focused Project or is no longer there. */
	let { focused, labels, onnewthread }: { focused?: string; labels: Map<string, string>; onnewthread(): void } = $props();

	const id = $props.id();
	let asking = $state.raw<{ thread: Thread; proceed(): void }>();
	let confirming = $state(false);
	let related = $state(false);
	let choosing = $state(false);
	let lost = $state.raw<{ thread: Thread; proceed?(): void }>();
	let choices = $state.raw<Choice[]>();
	let token = $state('');
	let busy = $state(false);
	let error = $state('');
	const chosen = $derived(choices?.find((choice) => choice.token === token));

	const agreed = new Set<string>();
	const place = $derived(focused);
	$effect(() => {
		void place;
		agreed.clear();
	});
	let settled = false;

	const name = (project: string, path: string) => labels.get(project) ?? basename(path, hostInfo());
	const target = $derived(asking?.thread.target);
	const here = $derived(focused && (labels.get(focused) ?? 'another Project'));

	/** Whether the user must first settle where the Thread a Chat holds acts. Runs `proceed` once they have. */
	export function divert(source: string | Thread, proceed: () => void): boolean {
		const thread = typeof source === 'string' ? threadOf(source) : source;
		if (settled || !thread?.target) return false;
		if (thread.target.lost) {
			void choose(thread, proceed);
			return true;
		}
		if (!focused || focused === thread.target.project || agreed.has(thread.id)) return false;
		asking = { thread, proceed };
		confirming = true;
		related = false;
		const assistant = assistantOfThread(thread.id)?.id;
		assistantFor(focused).then((found) => (related = !!found.assistant && found.assistant === assistant), () => {});
		return true;
	}

	/** Asks for another checkout for a Thread that lost its own. */
	export async function choose(thread: Thread, proceed?: () => void) {
		lost = { thread, proceed };
		choices = undefined;
		token = error = '';
		choosing = true;
		await list();
	}

	async function list() {
		const { thread } = lost!;
		try {
			const found = await targets(thread.id);
			if (lost?.thread.id === thread.id) choices = found;
		} catch (caught) {
			error = (caught as Error).message;
		}
	}

	function go(proceed?: () => void) {
		settled = true;
		proceed?.();
		settled = false;
	}

	function agree() {
		confirming = false;
		agreed.add(asking!.thread.id);
		go(asking!.proceed);
	}

	async function use() {
		busy = true;
		error = '';
		try {
			await retarget(lost!.thread.id, token);
			choosing = false;
			go(lost!.proceed);
		} catch (caught) {
			error = (caught as Error).message;
			token = '';
			await list();
		} finally {
			busy = false;
		}
	}
</script>

{#if confirming}
	<Dialog bind:open={confirming} title="Continue in {target && name(target.project, target.path)}?">
		{#if asking && target}
			<p>“{asking.thread.title}” works in {name(target.project, target.path)}, not in {here}, which you have open.</p>
			<p class="path">{shortenHome(target.path, hostInfo())}</p>
		{/if}
		{#snippet actions()}
			<Button onclick={() => (confirming = false)}>Cancel</Button>
			{#if related}<Button onclick={() => ((confirming = false), onnewthread())}>New Thread in {here}</Button>{/if}
			<Button variant="primary" onclick={agree}>Continue</Button>
		{/snippet}
	</Dialog>
{/if}

{#if choosing}
	<Dialog bind:open={choosing} title="Choose target" closeButton={false}>
		{#if lost?.thread.target}
			{@const { path, lost: why } = lost.thread.target}
			<p>{why === 'replaced' ? 'Something else is now at' : 'Nothing is left at'} the path “{lost.thread.title}” worked in, so it does nothing until you choose where it goes on.</p>
			<p class="path">{shortenHome(path, hostInfo())}</p>
			{#if choices?.length}
				<label for="{id}-target">Checkout</label>
				<Select id="{id}-target" bind:value={token}>
					<option disabled value="">Select a checkout…</option>
					{#each choices as choice (choice.token)}<option value={choice.token}>{name(choice.project, choice.path)}{choice.same ? ' (moved)' : ''}</option>{/each}
				</Select>
				{#if chosen}<p class="path">{shortenHome(chosen.path, hostInfo())}</p>{/if}
				<p>Automations you approved for the old one stay as they are until you review them again.</p>
			{:else if choices}
				<InlineWarning>No checkout of this Project could be verified. Open one, then try again.</InlineWarning>
			{:else if !error}
				<Loading label="Looking for checkouts…" />
			{/if}
		{/if}
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
		{#snippet actions()}
			<Button onclick={() => (choosing = false)}>Cancel</Button>
			<Button variant="primary" disabled={!chosen || busy} {busy} onclick={use}>Use checkout</Button>
		{/snippet}
	</Dialog>
{/if}

<style>
	p {
		margin: 0 0 var(--space-2);
		line-height: 1.5;
	}

	.path {
		overflow-wrap: anywhere;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	label {
		display: block;
		margin-block: var(--space-4) var(--space-1);
		color: var(--muted-fg);
	}
</style>
