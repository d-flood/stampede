<script lang="ts">
	import { logos } from '#lib/chat/sessions.ts';
	import { loadToolkit, phaseLabels, ready, setUp, setupError, stampedeReplacing, toolkit, underway } from '#lib/toolkit.svelte.ts';
	import Button from '#lib/ui/Button.svelte';
	import Card from '#lib/ui/Card.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Check from '~icons/ph/check-bold';

	let { settings = false }: { settings?: boolean } = $props();
	const id = $props.id();
	let help = $state(false);
	const accounts: Record<string, string> = { codex: 'ChatGPT', 'claude-code': 'Claude', antigravity: 'Google' };
	const progress = { ...phaseLabels, signingIn: 'Finish signing in with your browser on the computer running Stampede Work.' };
</script>

<div class="agents">
	{#if setupError()}
		<p role="alert">{setupError()}</p>
		<Button onclick={() => loadToolkit()}>Try again</Button>
	{:else if !toolkit()?.some((entry) => entry.work)}
		<Loading label="Checking for Agents…" />
	{:else}
		{#each toolkit() ?? [] as entry (entry.agent)}
			{@const work = entry.work}
			{@const agent = entry.agent}
			{@const Logo = logos[agent]}
			{#if work}
				<Card element="div" role="group" busy={underway(work.phase)} aria-labelledby="{id}-{agent}">
					<div class="row">
						<span class="logo"><Logo /></span>
						<div class="info">
							<strong id="{id}-{agent}">{settings ? entry.name : accounts[agent]}</strong>
							{#if work.phase}
								<Loading label={progress[work.phase]} still={!underway(work.phase)} />
							{:else if work.update}
								<p>{entry.name} {work.update} available</p>
							{:else if !entry.installed}
								<p>{settings ? 'Not installed' : 'Install ' + entry.name}</p>
							{:else if entry.signedIn !== true}
								<p>{entry.signedIn === false ? 'Sign in to ' + entry.name : 'Couldn’t verify sign-in'}</p>
							{:else}
								<p>{settings ? work.version ?? 'Installed' : entry.name}</p>
							{/if}
						</div>
						{#if !work.phase}
							{#if ready(entry) && !work.update}
								<span class="ready"><Check />Ready</span>
							{:else if work.update && entry.signedIn && work.configured}
								<Button disabled={stampedeReplacing()} onclick={() => setUp({ action: 'update', agents: [agent] })}>{work.error ? 'Retry' : 'Update'}</Button>
							{:else}
								<Button disabled={stampedeReplacing()} onclick={() => setUp({ action: 'connect', agent })}>
									{work.error ? 'Retry' : work.update ? 'Update & connect' : entry.installed && !entry.signedIn ? 'Sign in' : 'Connect'}
								</Button>
							{/if}
						{/if}
					</div>
					{#if work.error}<p role="alert">{work.error}</p>{/if}
				</Card>
			{/if}
		{/each}
		{#if !settings || stampedeReplacing() || toolkit()?.some((entry) => !ready(entry))}
			<p>{stampedeReplacing() ? 'Stampede is updating. You can set up Agents once it restarts.' : 'Stampede installs or updates the Agent you choose. You sign in directly with the provider.'}</p>
			{#if !settings}
				<div>
					<Button variant="link" aria-expanded={help} aria-controls="{id}-accounts" onclick={() => (help = !help)}>Need an account?</Button>
					<p id="{id}-accounts" hidden={!help}>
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

<style>
	.agents {
		display: grid;
		gap: var(--space-2);
	}

	.row, .ready {
		display: flex;
		align-items: center;
		gap: var(--space-3);
	}

	.logo {
		display: grid;
		font-size: var(--font-size-lg);
	}

	.info {
		flex: 1;
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.info > :global([role='status']) {
		line-height: 1.5;
	}

	strong {
		font-weight: 600;
	}

	.ready {
		gap: var(--space-1);
		color: var(--status-done);
		font-size: var(--font-size-sm);
	}

	p {
		margin: 0;
		font-size: var(--font-size-sm);
		color: var(--muted-fg);
		line-height: 1.5;
	}

	a {
		color: var(--accent);
	}

	[role='alert'] {
		margin-top: var(--space-2);
		color: var(--ansi-1);
	}
</style>
