<script lang="ts">
	import { excludeProject, home, readableProjects, type Readable } from '#lib/assistants.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename } from '#lib/paths.ts';
	import Dialog from '#lib/ui/Dialog.svelte';
	import InlineWarning from '#lib/ui/InlineWarning.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';

	let { open = $bindable(false) }: { open?: boolean } = $props();

	const id = $props.id();
	let projects = $state.raw<Readable[]>();
	let saving = $state<string>();
	let error = $state<string>();
	const changes = $derived(home()?.scopeRevision);

	$effect(() => {
		void changes;
		let stale = false;
		readableProjects().then((found) => !stale && (projects = found), (caught: Error) => !stale && (error = caught.message));
		return () => (stale = true);
	});

	/** The Threads that were given material from a Project before the user excluded it. */
	function holding(projectId: string) {
		return home()?.threads.filter(({ copied }) => copied?.some((project) => project.id === projectId)) ?? [];
	}

	async function choose(project: Readable, readable: boolean) {
		saving = project.id;
		error = undefined;
		try {
			await excludeProject(project.id, !readable);
			projects = await readableProjects();
		} catch (caught) {
			error = (caught as Error).message;
		} finally {
			saving = undefined;
		}
	}
</script>

<Dialog bind:open wide fit title="What Home can read">
	<div class="body">
		<p>When you ask, Home can read your Drawer Chats, and the files and Chats of the Projects turned on here, open or closed. Turning a Project off takes effect at once. Its own Chats carry on, and your History still shows it.</p>
		{#if error}<InlineWarning role="alert">{error}</InlineWarning>{/if}
		{#if projects}
			<ul aria-label="Projects">
				{#each projects as project (project.id)}
					{@const held = holding(project.id)}
					{@const name = basename(project.path, hostInfo())}
					<li>
						<div class="text">
							<span class="name" id="{id}-{project.id}">{name}</span>
							<small id="{id}-{project.id}-path">{project.path}{project.open ? '' : ' · Closed'}</small>
							{#if project.within}
								<small>Covered by the exclusion for {basename(project.within, hostInfo())}</small>
							{:else if held.length}
								<InlineWarning>{held.map(({ title }) => `“${title}”`).join(', ')} may still mention it. Stampede can’t take back what an Agent already read; a new Session with a clean start won’t have it.</InlineWarning>
							{/if}
						</div>
						<Toggle aria-labelledby="{id}-{project.id}" aria-describedby="{id}-{project.id}-path" disabled={!!project.within || saving === project.id} bind:checked={() => !project.excluded && !project.within, (readable) => choose(project, readable)} />
					</li>
				{:else}
					<li>No Projects yet.</li>
				{/each}
			</ul>
		{:else if !error}
			<Loading label="Loading Projects…" />
		{/if}
	</div>
</Dialog>

<style>
	.body {
		display: flex;
		flex-direction: column;
		gap: var(--space-4);
		padding: var(--space-4) var(--space-6) var(--space-6);
		overflow-y: auto;
	}

	p {
		margin: 0;
		color: var(--muted-fg);
		line-height: 1.5;
	}

	ul {
		display: flex;
		flex-direction: column;
		gap: var(--space-4);
		margin: 0;
		padding: 0;
		list-style: none;
	}

	li {
		display: flex;
		align-items: flex-start;
		justify-content: space-between;
		gap: var(--space-4);
	}

	.text {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.name {
		font-weight: 500;
	}

	small {
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}
</style>
