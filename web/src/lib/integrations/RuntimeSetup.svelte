<script lang="ts">
	import { nameOf } from '#lib/assistants.svelte.ts';
	import { hostName } from '#lib/config.svelte.ts';
	import { integrationsView, interpreters, setUp, type Runtime } from '#lib/integrations.svelte.ts';
	import Source from '#lib/integrations/Source.svelte';
	import Button from '#lib/ui/Button.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';

	/** Lets the user review how a program a server lacks would be installed, start that once, and get back to it. */
	let { integrationId, revision, runtime, onrun }: { integrationId: string; revision: number; runtime: Runtime; onrun(terminalId: string): void } = $props();

	const id = $props.id();
	const who = $derived(nameOf(integrationsView.assistant));
	const setup = $derived(runtime.setup);
	let busy = $state(false);
	let error = $state<string>();

	async function start() {
		if (busy || !setup) return;
		busy = true;
		error = undefined;
		try {
			const terminalId = await setUp(integrationId, revision, runtime, setup);
			if (terminalId && setup.kind === 'command') onrun(terminalId);
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

{#if runtime.terminalId || setup}
	<section aria-labelledby="{id}-setup">
		<h5 id="{id}-setup">Set up {runtime.program}</h5>
		{#if runtime.terminalId}
			<p>{setup?.kind === 'command' ? `The command waits in a Terminal for you to run. Once it’s done, check again.` : `Its setup is open in a Terminal. When it ends, Stampede looks for ${runtime.program} and carries on.`}</p>
			<div><Button variant="primary" onclick={() => onrun(runtime.terminalId!)}>Open Terminal</Button></div>
		{:else if setup}
			{#if setup.kind === 'guided'}
				<dl>
					<dt>Source</dt>
					<dd><code>{setup.source}</code></dd>
					<dt>Version</dt>
					<dd title="SHA-256 {setup.sha256}">{setup.version} · <code>{setup.sha256.slice(0, 12)}</code></dd>
					<dt>Goes in</dt>
					<dd><code>{setup.folder}</code></dd>
					<dt>For</dt>
					<dd>{who}’s MCP servers alone. Your PATH and other programs stay as they are.</dd>
					<dt>Access</dt>
					<dd>Your account’s, without administrator rights</dd>
				</dl>
			{:else if setup.kind === 'script'}
				<InlineWarning>This is executable code. Installing runs it once, exactly as shown, with your account’s full access to this Host. Stampede gives it no administrator rights and none of your secrets for {who}’s servers.</InlineWarning>
				<dl>
					<dt>Runs with</dt>
					<dd>{interpreters[setup.interpreter].name}</dd>
					<dt>Runs in</dt>
					<dd><code>{setup.folder}</code></dd>
				</dl>
				<Source label="Installer for {runtime.program}" code={setup.content} path="install.{interpreters[setup.interpreter].extension}" />
			{:else}
				<p>This step is yours. Stampede puts the command in a Terminal on {hostName() ?? 'this Host'} without running it, and you can change it there first. It may ask for administrator rights.</p>
				<Source label="Command for {runtime.program}" code={setup.command} path="install.sh" />
			{/if}
			<div><Button variant="primary" disabled={busy} {busy} onclick={start}>{setup.kind === 'command' ? 'Put in a Terminal' : `Install ${runtime.program}${runtime.attempts ? ' again' : ''}`}</Button></div>
		{/if}
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
	</section>
{/if}

<style>
	section {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
		overflow-wrap: anywhere;
	}

	h5,
	p,
	dd {
		margin: 0;
	}

	h5 {
		font-size: inherit;
		font-weight: 500;
	}

	p,
	dt {
		color: var(--muted-fg);
	}

	dl {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: var(--space-1) var(--space-4);
		margin: 0;
	}

	code {
		font-family: var(--font-mono);
		font-size: var(--font-size-sm);
	}
</style>
