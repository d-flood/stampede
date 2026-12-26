<script lang="ts">
	import { nameOf } from '#lib/assistants.svelte.ts';
	import { ago } from '#lib/chat/sessions.ts';
	import { check, choose, integrationsView, type Server, type ServerTool } from '#lib/integrations.svelte.ts';
	import CredentialField from '#lib/integrations/CredentialField.svelte';
	import RuntimeSetup from '#lib/integrations/RuntimeSetup.svelte';
	import Button from '#lib/ui/Button.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';

	/** How far an approved MCP server gets, what it still needs, and the tools of it that its Assistant may use. */
	let { integrationId, revision, name, server, host, exposed, onrun }: {
		integrationId: string;
		revision: number;
		name: string;
		server: Server;
		/** Where a remote one is. */
		host?: string;
		/** Whether others on the network could read what it is sent. */
		exposed: boolean;
		onrun(terminalId: string): void;
	} = $props();

	const id = $props.id();
	const who = $derived(nameOf(integrationsView.assistant));
	const steps = $derived([
		{ step: 'installation', label: 'Installed', passed: 'Yes' },
		{ step: 'connection', label: 'Connected', passed: 'Yes' },
		{ step: 'authentication', label: 'Sign-in', passed: server.credentials.length ? 'Sent' : 'Not asked for' },
		{ step: 'discovery', label: 'Tools', passed: 'Listed' }
	] as const);

	let error = $state<string>();
	let saving = $state<string>();

	async function attempt(what: string, work: () => Promise<void>) {
		saving = what;
		error = undefined;
		try {
			await work();
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			saving = undefined;
		}
	}

	function recipient(name: string) {
		if (!host) return `Given only to this program, as its ${name} environment variable.`;
		const how = name.toLowerCase() === 'authorization' ? 'as a bearer token in the Authorization header' : `in the ${name} header`;
		return `Sent only to ${host}, ${how}.${exposed ? ' Its address isn’t encrypted, so others on the network could read it.' : ''}`;
	}

	const toggle = (tool: ServerTool, enabled: boolean) => attempt(tool.name, () => choose(integrationId, revision, tool, enabled));
</script>

<section aria-labelledby="{id}-connection">
	<div class="bar">
		<h5 id="{id}-connection">Connection{#if server.checkedAt && !server.checking}<span>{' · '}checked {ago(server.checkedAt)}</span>{/if}</h5>
		<Button disabled={server.checking || !!saving} onclick={() => attempt('', () => check(integrationId, revision))}>{server.report ? 'Check again' : 'Check now'}</Button>
	</div>
	{#if server.checking}
		<Loading label="Connecting to {name}…" />
	{:else if server.report}
		<dl>
			{#each steps as { step, label, passed } (step)}
				{@const { state, detail } = server.report[step]}
				<dt>{label}</dt>
				<dd>{#if detail}<InlineWarning>{detail}</InlineWarning>{:else}{state === 'passed' ? passed : 'Not reached'}{/if}</dd>
			{/each}
		</dl>
	{:else}
		<p>Stampede hasn’t tried it yet.</p>
	{/if}
	{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
</section>
{#each server.runtimes as runtime (runtime.program)}
	<RuntimeSetup {integrationId} {revision} {runtime} {onrun} />
{/each}
{#if server.credentials.length}
	<section aria-labelledby="{id}-credentials">
		<h5 id="{id}-credentials">Secrets it needs</h5>
		{#if server.storage.problem}
			<InlineWarning>{server.storage.problem}</InlineWarning>
		{:else}
			<p>Kept in this Host’s {server.storage.place}. Chats and other servers never get them.</p>
			{#each server.credentials as credential (`${revision}:${credential.name}:${credential.savedAt}`)}
				<CredentialField {integrationId} {revision} {credential} recipient={recipient(credential.name)} />
			{/each}
		{/if}
	</section>
{/if}
{#if server.tools.length}
	<section aria-labelledby="{id}-tools">
		<h5 id="{id}-tools">Tools {who} may use</h5>
		<p>{who} can use the ones you turn on in any of its Threads, without asking each time. New and changed tools start off.</p>
		<ul aria-labelledby="{id}-tools">
			{#each server.tools as tool (tool.name)}
				<li>
					<div class="text">
						<code id="{id}-{tool.name}">{tool.name}</code>
						<small id="{id}-{tool.name}-about">{tool.description || 'The server doesn’t describe it.'}{tool.readOnly ? ' The server says it only reads.' : ''}</small>
						{#if !tool.offered}<InlineWarning>The server no longer offers this tool.</InlineWarning>
						{:else if tool.changed}<InlineWarning>The server changed this tool, so it was turned off. Review it before turning it on again.</InlineWarning>{/if}
					</div>
					<Toggle aria-labelledby="{id}-{tool.name}" aria-describedby="{id}-{tool.name}-about" disabled={saving === tool.name || (!tool.offered && !tool.enabled)} bind:checked={() => tool.enabled, (enabled) => toggle(tool, enabled)} />
				</li>
			{/each}
		</ul>
	</section>
{/if}

<style>
	section,
	ul,
	.text {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		min-width: 0;
		overflow-wrap: anywhere;
	}

	ul {
		gap: var(--space-3);
		margin: 0;
		padding: 0;
		list-style: none;
	}

	.text {
		gap: var(--space-1);
	}

	li,
	.bar {
		display: flex;
		align-items: flex-start;
		justify-content: space-between;
		gap: var(--space-4);
	}

	.bar {
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	h5,
	p {
		margin: 0;
	}

	h5 {
		font-size: inherit;
		font-weight: 500;
	}

	h5 span {
		font-weight: 400;
	}

	h5 span,
	p,
	dt,
	small {
		color: var(--muted-fg);
	}

	small,
	code {
		font-size: var(--font-size-sm);
	}

	small {
		white-space: pre-line;
	}

	code {
		font-family: var(--font-mono);
	}

	dl {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: var(--space-1) var(--space-4);
		margin: 0;
	}

	dd {
		margin: 0;
		overflow-wrap: anywhere;
	}
</style>
