<script lang="ts">
	import type { Agent } from '#lib/config.svelte.ts';
	import { logos } from '#lib/chat/sessions.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import {
		cancelSetup,
		loadToolkit,
		phaseLabels,
		ready,
		setUp,
		setupError,
		signIn,
		signOut,
		stampedeReplacing,
		submitAuthCode,
		switchAccount,
		toolkit,
		underway,
		type IntegrationAccount,
		type SetupStep,
		type ToolkitAgent
	} from '#lib/toolkit.svelte.ts';
	import Elapsed from '#lib/chat/Elapsed.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Caret from '#lib/ui/Caret.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import ArrowSquareOut from '~icons/ph/arrow-square-out';
	import ArrowsLeftRight from '~icons/ph/arrows-left-right';
	import Check from '~icons/ph/check-bold';
	import Copy from '~icons/ph/copy';
	import DotsThree from '~icons/ph/dots-three-bold';
	import Key from '~icons/ph/key';
	import SignOut from '~icons/ph/sign-out';
	import TerminalWindow from '~icons/ph/terminal-window';

	let {
		settings = false,
		agents: provided,
		onterminal
	}: {
		settings?: boolean;
		agents?: ToolkitAgent[];
		onterminal?: (agent: Agent, step: SetupStep) => void;
	} = $props();

	const id = $props.id();
	let help = $state(false);
	let more = $state(false);
	let codes = $state<Partial<Record<Agent, string>>>({});
	let codeErrors = $state<Partial<Record<Agent, string>>>({});
	let copied = $state<Agent | null>(null);
	let confirmSignOut = $state<{ entry: ToolkitAgent; switching: boolean } | null>(null);
	let confirmOpenCode = $state<{ integration: string; account: IntegrationAccount } | null>(null);
	const detailsOpen = new SvelteSet<Agent>();

	const work = $derived(hostInfo().edition === 'work');
	const list = $derived(provided ?? toolkit());
	const primary = $derived(
		work
			? (list ?? [])
			: (list ?? []).filter((entry) => entry.featured || entry.installed || !!entry.work?.phase || !!entry.work?.error)
	);
	const others = $derived(work ? [] : (list ?? []).filter((entry) => !primary.includes(entry)));

	const accounts: Record<string, string> = { codex: 'ChatGPT', 'claude-code': 'Claude', antigravity: 'Google' };

	function titleFor(entry: ToolkitAgent) {
		return work && !settings ? (accounts[entry.agent] ?? entry.name) : entry.name;
	}

	function accountSummary(entry: ToolkitAgent) {
		const account = entry.account;
		if (account) {
			const parts = [account.identity, account.detail].filter(Boolean);
			if (parts.length) return parts.join(' · ');
		}
		return settings ? (entry.work?.version ?? 'Installed') : entry.name;
	}

	function hostLabel(url: string) {
		try {
			return new URL(url).hostname;
		} catch {
			return 'sign-in page';
		}
	}

	function toggleDetails(agent: Agent) {
		if (detailsOpen.has(agent)) detailsOpen.delete(agent);
		else detailsOpen.add(agent);
	}

	async function copyCode(agent: Agent, code: string) {
		try {
			await navigator.clipboard.writeText(code);
			copied = agent;
			setTimeout(() => {
				if (copied === agent) copied = null;
			}, 2000);
		} catch {
			// Clipboard may be unavailable outside secure contexts; user can still select the code directly.
		}
	}

	async function submitCode(agent: Agent) {
		const value = codes[agent]?.trim();
		if (!value) return;
		codeErrors = { ...codeErrors, [agent]: undefined };
		const refusal = await submitAuthCode(agent, value);
		if (refusal) {
			codeErrors = { ...codeErrors, [agent]: refusal };
		} else {
			codes = { ...codes, [agent]: '' };
		}
	}

	function primarySignIn(entry: ToolkitAgent) {
		if (work && (!entry.work?.configured || entry.work.required)) {
			void setUp({ action: 'connect', agent: entry.agent });
		} else {
			void signIn(entry.agent);
		}
	}

	function menuItems(entry: ToolkitAgent) {
		const agent = entry.agent;
		const account = entry.account;
		const items = [];
		if (entry.installed && (entry.signedIn === true || agent === 'opencode')) {
			if (agent !== 'opencode') {
				const blocked = account?.canSignOut === false;
				items.push({
					label: 'Switch account',
					icon: ArrowsLeftRight,
					disabled: stampedeReplacing() || blocked,
					hint: blocked ? (account?.sourceHint ?? 'Managed externally') : undefined,
					onselect: () => (confirmSignOut = { entry, switching: true })
				});
				items.push({
					label: 'Sign out',
					icon: SignOut,
					disabled: stampedeReplacing() || blocked,
					hint: blocked ? (account?.sourceHint ?? 'Managed externally') : undefined,
					onselect: () => (confirmSignOut = { entry, switching: false })
				});
			} else {
				items.push({
					label: 'Sign in for OpenCode Go',
					icon: Key,
					disabled: stampedeReplacing(),
					onselect: () => void signIn(agent, { integrationId: 'opencode', methodId: 'device' })
				});
				if (onterminal) items.push({
					label: 'Connect provider in Terminal',
					icon: TerminalWindow,
					onselect: () => onterminal(agent, 'signin')
				});
			}
			if (onterminal) {
				items.push({
					label: 'Open in Terminal',
					icon: TerminalWindow,
					onselect: () => onterminal(agent, 'terminal')
				});
			}
		} else if (entry.installed) {
			items.push({
				label: 'Sign in with a code',
				icon: Key,
				disabled: stampedeReplacing(),
				onselect: () => void signIn(agent, { mode: 'code' })
			});
			if (onterminal) {
				items.push({
					label: 'Use Terminal to sign in',
					icon: TerminalWindow,
					onselect: () => onterminal(agent, 'signin')
				});
			}
		} else if (onterminal) {
			items.push({
				label: 'Install in Terminal',
				icon: TerminalWindow,
				onselect: () => onterminal(agent, 'install')
			});
		}
		return items;
	}

	function confirmAgentSignOut() {
		if (!confirmSignOut) return;
		const { entry, switching } = confirmSignOut;
		confirmSignOut = null;
		void (switching ? switchAccount(entry.agent) : signOut(entry.agent));
	}

	function confirmOpenCodeSignOut() {
		if (!confirmOpenCode) return;
		const cred = confirmOpenCode.account.id;
		confirmOpenCode = null;
		void signOut('opencode', cred);
	}
</script>

{#snippet card(entry: ToolkitAgent)}
	{@const details = entry.work}
	{@const agent = entry.agent}
	{@const Logo = logos[agent]}
	{@const title = titleFor(entry)}
	{@const actions = details?.phase ? [] : menuItems(entry)}
	{@const auth = details?.auth}
	<Card element="div" role="group" busy={underway(details?.phase)} aria-labelledby="{id}-{agent}">
		<div class="row">
			<span class="logo"><Logo /></span>
			<div class="info">
				<div class="heading">
					<strong id="{id}-{agent}">{title}</strong>
					{#if settings && entry.installed && details?.version}
						<span class="version">{details.version}</span>
					{/if}
				</div>
				{#if details?.phase}
					{#if auth}
						<p>{auth.kind === 'pasteCode' && auth.submitting ? 'Verifying sign-in…' : auth.kind === 'deviceCode' ? 'Waiting for approval…' : 'Waiting for sign-in…'}</p>
					{:else}
						<div class="progress">
							<Loading label={phaseLabels[details.phase]} still={!underway(details.phase)} />
							{#if details.startedAt}<Elapsed startedAt={details.startedAt} />{/if}
						</div>
						{#if details.progress}<p class="output">{details.progress}</p>{/if}
					{/if}
				{:else if agent === 'opencode' && entry.signedIn !== true}
					<p>Free models without sign-in{#if details?.update} · {details.update} available{/if}</p>
				{:else if !entry.installed}
					<p>{settings ? 'Not installed' : 'Install ' + entry.name}</p>
				{:else if entry.signedIn !== true}
					<p>{entry.signedIn === false ? (settings ? 'Not signed in' : 'Sign in to ' + entry.name) : (work ? 'Couldn’t verify sign-in' : 'Installed')}</p>
				{:else if details?.update && !entry.account}
					<p>{entry.name} {details.update} available</p>
				{:else}
					<p>{accountSummary(entry)}{#if details?.update} · {details.update} available{/if}</p>
				{/if}
			</div>
			<div class="controls">
				{#if details?.phase}
					{#if ['queued', 'installing', 'signingIn'].includes(details.phase) && !auth}
						<Button variant="ghost" size="sm" onclick={() => void cancelSetup(agent)}>Cancel</Button>
					{/if}
				{:else if !entry.installed}
					<Button disabled={stampedeReplacing()} onclick={() => void setUp({ action: 'connect', agent })}>
						{details?.error ? 'Retry' : work && !settings ? 'Connect' : 'Install'}
					</Button>
				{:else if agent !== 'opencode' && entry.signedIn !== true}
					<Button disabled={stampedeReplacing()} onclick={() => primarySignIn(entry)}>
						{details?.error ? 'Retry' : work && details?.update && details.required ? 'Update & connect' : 'Sign in'}
					</Button>
				{:else if details?.update && (settings || details.configured)}
					<Button disabled={stampedeReplacing()} onclick={() => void setUp({ action: 'update', agents: [agent] })}>
						{details.error ? 'Retry' : 'Update'}
					</Button>
				{:else if ready(entry)}
					<span class="ready"><Check aria-hidden="true" />Ready</span>
				{:else}
					<Button disabled={stampedeReplacing()} onclick={() => void setUp({ action: 'connect', agent })}>
						{details?.error ? 'Retry' : 'Connect'}
					</Button>
				{/if}
				{#if actions.length}
					<Menu items={actions} align="end">
						{#snippet trigger(props)}
							<IconButton {...props} label="More actions for {title}"><DotsThree /></IconButton>
						{/snippet}
					</Menu>
				{/if}
			</div>
		</div>

		{#if auth}
			<div class="auth">
				{#if auth.kind === 'browser'}
					<p>{auth.openedOnHost ? 'Finish in the browser window that opened.' : 'Open the link below to sign in.'}</p>
					<div class="auth-actions">
						{#if auth.url}
							<Button href={auth.url} target="_blank" rel="noopener noreferrer"><ArrowSquareOut aria-hidden="true" />Open sign-in page</Button>
						{/if}
						{#if auth.canUseCode}
							<Button variant="ghost" size="sm" onclick={() => void signIn(agent, { mode: 'code' })}>Use a code instead</Button>
						{/if}
						<Button variant="ghost" size="sm" onclick={() => void cancelSetup(agent)}>Cancel</Button>
					</div>
				{:else if auth.kind === 'deviceCode'}
					<p>Open the sign-in page and enter this code:</p>
					<div class="code-row">
						<code class="device-code">{auth.code}</code>
						<Button size="sm" onclick={() => void copyCode(agent, auth.code)}>
							{#if copied === agent}<Check aria-hidden="true" />Copied{:else}<Copy aria-hidden="true" />Copy{/if}
						</Button>
					</div>
					<div class="auth-actions">
						<Button href={auth.url} target="_blank" rel="noopener noreferrer"><ArrowSquareOut aria-hidden="true" />Open {hostLabel(auth.url)}</Button>
						<Button variant="ghost" size="sm" onclick={() => void cancelSetup(agent)}>Cancel</Button>
					</div>
				{:else if auth.kind === 'pasteCode'}
					<p>{auth.prompt}</p>
					<div class="auth-actions">
						<Button href={auth.url} target="_blank" rel="noopener noreferrer"><ArrowSquareOut aria-hidden="true" />Open sign-in page</Button>
					</div>
					<form class="code-form" onsubmit={(event) => { event.preventDefault(); void submitCode(agent); }}>
						<TextField
							mono
							bind:value={codes[agent]}
							aria-label="Authorization code"
							placeholder="Paste code or callback URL"
							autocomplete="off"
							spellcheck={false}
							disabled={auth.submitting}
						/>
						<div class="auth-actions">
							<Button type="submit" variant="primary" size="sm" disabled={auth.submitting || !codes[agent]?.trim()} busy={auth.submitting}>
								{auth.submitting ? 'Verifying…' : 'Continue'}
							</Button>
							<Button type="button" variant="ghost" size="sm" onclick={() => void cancelSetup(agent)}>Cancel</Button>
						</div>
					</form>
					{#if codeErrors[agent] || auth.notice}
						<div class="auth-notice"><InlineWarning role="alert">{codeErrors[agent] ?? auth.notice}</InlineWarning></div>
					{/if}
				{/if}
			</div>
		{/if}

		{#if settings && agent === 'opencode' && entry.integrations?.length}
			<div class="integrations">
				{#each entry.integrations as integration (integration.id)}
					<div class="integration">
						<span class="integration-name">{integration.name}</span>
						<div class="integration-accounts">
							{#each integration.accounts as acc (acc.id)}
								<div class="integration-account">
									<span class="account-label">{acc.identity ?? acc.label}</span>
									<span class="account-method">{acc.method === 'key' ? 'API key' : acc.method === 'oauth' ? 'OAuth' : acc.method}</span>
									{#if integration.accounts.length > 1}
										{#if acc.active}
											<span class="active-mark"><Check aria-hidden="true" />Active</span>
										{:else}
											<Button variant="ghost" size="sm" disabled={!!details?.phase || stampedeReplacing()} onclick={() => void switchAccount('opencode', { credentialId: acc.id })}>Use</Button>
										{/if}
									{/if}
									<IconButton
										label="Sign out {acc.identity ?? acc.label} from {integration.name}"
										disabled={!!details?.phase || stampedeReplacing()}
										onclick={() => (confirmOpenCode = { integration: integration.name, account: acc })}
									><SignOut /></IconButton>
								</div>
							{/each}
						</div>
					</div>
				{/each}
			</div>
		{/if}

		{#if details?.error}
			<div class="failure">
				<InlineWarning role="alert">{details.error}</InlineWarning>
				{#if onterminal || details.errorDetail}
					<div class="failure-actions">
						{#if onterminal}
							<Button variant="ghost" size="sm" onclick={() => onterminal(agent, !entry.installed ? 'install' : 'signin')}>
								<TerminalWindow aria-hidden="true" />Open in Terminal
							</Button>
						{/if}
						{#if details.errorDetail}
							<Button variant="link" size="sm" aria-expanded={detailsOpen.has(agent)} onclick={() => toggleDetails(agent)}>
								<Caret />{detailsOpen.has(agent) ? 'Hide details' : 'Show details'}
							</Button>
						{/if}
					</div>
					{#if details.errorDetail && detailsOpen.has(agent)}
						<pre class="detail">{details.errorDetail}</pre>
					{/if}
				{/if}
			</div>
		{/if}
	</Card>
{/snippet}

<div class="agents">
	{#if setupError()}
		<InlineWarning role="alert">{setupError()}</InlineWarning>
		<div><Button onclick={() => void loadToolkit()}>Try again</Button></div>
	{:else if !list?.length}
		<Loading label="Checking for Agents…" />
	{:else}
		{#each primary as entry (entry.agent)}{@render card(entry)}{/each}
		{#if others.length}
			<div class="more-toggle">
				<Button variant="link" aria-expanded={more} aria-controls="{id}-more" onclick={() => (more = !more)}>
					<Caret />More Agents
				</Button>
			</div>
			<div class="agents" id="{id}-more" hidden={!more}>
				{#each others as entry (entry.agent)}{@render card(entry)}{/each}
			</div>
		{/if}
		{#if !settings || stampedeReplacing() || list.some((entry) => !ready(entry))}
			<p class="footnote">
				{stampedeReplacing()
					? 'Stampede is updating. You can set up Agents once it restarts.'
					: 'Stampede runs each Agent’s own installer and sign-in. Your sign-in stays with the Agent.'}
			</p>
			{#if work && !settings}
				<div>
					<Button variant="link" aria-expanded={help} aria-controls="{id}-accounts" onclick={() => (help = !help)}>Need an account?</Button>
					<p class="footnote" id="{id}-accounts" hidden={!help}>
						Create an account with <a href="https://chatgpt.com/" target="_blank" rel="noopener noreferrer">ChatGPT</a>,
						<a href="https://claude.ai/" target="_blank" rel="noopener noreferrer">Claude</a> or
						<a href="https://accounts.google.com/signup" target="_blank" rel="noopener noreferrer">Google</a>,
						then return here. Check that your plan includes the Agent you want to use.
					</p>
				</div>
			{/if}
		{/if}
	{/if}
</div>

<Dialog
	bind:open={() => !!confirmSignOut, (value) => { if (!value) confirmSignOut = null; }}
	title="{confirmSignOut?.switching ? 'Switch account for' : 'Sign out of'} {confirmSignOut?.entry.name ?? ''}?"
	description="{confirmSignOut?.switching ? 'This signs out the current account before you sign in with another. If you don’t finish, you’ll be left signed out.' : 'Your sign-in will be removed from this Host.'} Active Chats may stop working until started again."
>
	{#snippet actions()}
		<Button onclick={() => (confirmSignOut = null)}>Cancel</Button>
		<Button variant="primary" tone="danger" onclick={confirmAgentSignOut}>{confirmSignOut?.switching ? 'Switch account' : 'Sign out'}</Button>
	{/snippet}
</Dialog>

<Dialog
	bind:open={() => !!confirmOpenCode, (value) => { if (!value) confirmOpenCode = null; }}
	title="Sign out of {confirmOpenCode?.integration ?? ''}?"
	description="Remove “{confirmOpenCode?.account.identity ?? confirmOpenCode?.account.label ?? ''}” from OpenCode on this Host?"
>
	{#snippet actions()}
		<Button onclick={() => (confirmOpenCode = null)}>Cancel</Button>
		<Button variant="primary" tone="danger" onclick={confirmOpenCodeSignOut}>Sign out</Button>
	{/snippet}
</Dialog>

<style>
	.agents {
		display: grid;
		gap: var(--space-2);
	}

	.agents[hidden] {
		display: none;
	}

	.row,
	.controls,
	.ready,
	.heading {
		display: flex;
		align-items: center;
		gap: var(--space-2);
	}

	.row {
		gap: var(--space-3);
	}

	.controls {
		flex: none;
	}

	.logo {
		display: grid;
		flex: none;
		place-items: center;
		font-size: var(--font-size-lg);
	}

	.info {
		flex: 1;
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.heading {
		flex-wrap: wrap;
		gap: var(--space-2);
	}

	.version {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-family: var(--font-mono);
	}

	.progress {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		font-size: var(--font-size-sm);
		line-height: 1.5;
	}

	.output {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	strong {
		font-weight: 600;
	}

	.ready {
		gap: var(--space-1);
		color: var(--status-done);
		font-size: var(--font-size-sm);
		font-weight: 500;
	}

	p {
		margin: 0;
		font-size: var(--font-size-sm);
		color: var(--muted-fg);
		line-height: 1.5;
	}

	.footnote a {
		color: var(--accent);
	}

	.auth {
		display: grid;
		gap: var(--space-2);
		margin-top: var(--space-3);
		padding: var(--space-3);
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-md);
		background: var(--plane);
	}

	.auth-actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.code-row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.device-code {
		box-sizing: border-box;
		display: inline-flex;
		align-items: center;
		min-height: var(--target-min);
		padding: 0 var(--space-3);
		border: var(--border-width) solid var(--border-strong);
		border-radius: var(--radius-sm);
		background: var(--color-bg);
		color: var(--color-fg);
		font-family: var(--font-mono);
		font-size: var(--font-size-lg);
		font-weight: 600;
		letter-spacing: 0.08em;
		user-select: all;
	}

	.code-form {
		display: grid;
		gap: var(--space-2);
	}

	.auth-notice {
		margin-top: var(--space-1);
	}

	.integrations {
		display: grid;
		gap: var(--space-2);
		margin-top: var(--space-3);
		padding-top: var(--space-3);
		border-top: var(--border-width) solid var(--border);
	}

	.integration {
		display: grid;
		gap: var(--space-1);
	}

	.integration-name {
		font-size: var(--font-size-sm);
		font-weight: 500;
		color: var(--color-fg);
	}

	.integration-accounts {
		display: grid;
		gap: var(--space-1);
	}

	.integration-account {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
		padding-left: var(--space-2);
		font-size: var(--font-size-sm);
	}

	.account-label {
		color: var(--color-fg);
		overflow-wrap: anywhere;
	}

	.account-method {
		color: var(--muted-fg);
		margin-right: auto;
	}

	.active-mark {
		display: inline-flex;
		align-items: center;
		gap: var(--space-1);
		color: var(--status-done);
		font-size: var(--font-size-sm);
		font-weight: 500;
	}

	.failure {
		display: grid;
		gap: var(--space-2);
		margin-top: var(--space-3);
		padding: var(--space-2) var(--space-3);
		border: var(--border-width) solid color-mix(in oklab, var(--ansi-1) 30%, var(--border));
		border-radius: var(--radius-md);
		background: var(--error-bg);
	}

	.failure-actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.detail {
		margin: 0;
		padding: var(--space-2);
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-sm);
		background: var(--color-bg);
		color: var(--muted-fg);
		font-family: var(--font-mono);
		font-size: var(--font-size-caption);
		line-height: 1.45;
		max-height: 12rem;
		overflow: auto;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		user-select: text;
	}

	.more-toggle {
		justify-self: start;
	}
</style>
