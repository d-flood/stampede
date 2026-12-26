<script lang="ts">
	import { projectLocations } from '#lib/config.svelte.ts';
	import type { Device, ServerMessage } from '#lib/device.svelte.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { basename, dirname, isAbsolute } from '#lib/paths.ts';
	import Button from '#lib/ui/Button.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import ListLabel from '#lib/ui/ListLabel.svelte';
	import Menu from '#lib/ui/Menu.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import { Command, computeCommandScore } from 'bits-ui';
	import ArrowLeft from '~icons/ph/arrow-left';
	import ArrowUp from '~icons/ph/arrow-up';
	import CaretDown from '~icons/ph/caret-down';
	import CaretRight from '~icons/ph/caret-right';
	import FolderPlus from '~icons/ph/folder-plus';
	import FolderSimple from '~icons/ph/folder-simple';

	type Listing = Extract<ServerMessage, { type: 'picker.listed' }>;
	type Props = {
		device: Device;
		onopen(path: string, create?: string): Promise<{ error?: string }>;
		onlocate(): void;
		autofocus?: boolean;
	};

	let { device, onopen, onlocate, autofocus = true }: Props = $props();

	let roots = $state.raw<Listing>();
	let listing = $state.raw<Listing>();
	let trail = $state.raw<string[]>([]);
	let query = $state('');
	let beforeCreate = $state.raw<string[]>();
	const creating = $derived(beforeCreate !== undefined);
	let folder = $state('');
	let busy = $state(false);
	let error = $state<string>();

	const host = $derived(hostInfo());
	const current = $derived(trail.at(-1));
	const directories = $derived(listing?.directories ?? []);
	const locations = $derived(projectLocations().map(({ path }) => path).join(', '));
	const drives = $derived(host.os === 'windows' ? roots?.directories.filter((path) => dirname(path, host) === path) ?? [] : []);
	const shortcuts = $derived.by(() => {
		const places = new Map<string, string>();
		for (const path of roots?.locations ?? []) places.set(path, path);
		if (roots?.documents) places.set(roots.documents, 'Documents');
		if (roots?.desktop) places.set(roots.desktop, 'Desktop');
		if (host.home) places.set(host.os === 'windows' ? host.home : '~', host.home);
		for (const path of drives) places.set(path, path);
		return [...places].map(([path, label]) => ({ label, onselect: () => browse([path]) }));
	});

	$effect(() => {
		const path = current;
		function load() {
			const requestId = crypto.randomUUID();
			listing = undefined;
			device.send({ type: 'picker.list', requestId, path });
			return requestId;
		}
		let pending = load();
		return device.listen({ message(message) {
			if (message.type === 'hello') busy = false;
			if (message.type === 'hello' || (message.type === 'config.changed' && !path)) pending = load();
			if (message.type !== 'picker.listed' || message.requestId !== pending) return;
			listing = message;
			if (!path) roots = message;
		} });
	});

	const typed = $derived(query.startsWith('~') || isAbsolute(query, host) ? query : undefined);
	const matches = $derived(
		query
			? directories
					.map((path) => ({ path, score: computeCommandScore(typed ? path : name(path), query) }))
					.filter(({ score }) => score > 0)
					.sort((a, b) => b.score - a.score)
					.map(({ path }) => path)
			: directories
	);
	const shared = $derived(roots?.locations.length === 1 ? roots.locations[0] : undefined);
	const location = $derived(current ?? shared);
	const folderPath = $derived(location === '~' ? host.home : location);
	const parentPath = $derived(folderPath && dirname(folderPath, host));

	function name(path: string) {
		return basename(path, host);
	}

	function browse(next: string[]) {
		trail = next;
		query = '';
		error = undefined;
	}

	function start() {
		const parent = current ?? roots?.locations[0] ?? roots?.documents ?? roots?.desktop ?? host.home;
		folder = typed ? '' : query;
		beforeCreate = trail;
		browse(current ? trail : [parent]);
	}

	function cancel() {
		browse(beforeCreate ?? []);
		beforeCreate = undefined;
	}

	async function open(path: string, create?: string) {
		if (busy) return;
		busy = true;
		error = (await onopen(path, create)).error;
		busy = false;
	}
</script>

<div class="toolbar">
	{#if current && (!creating || trail.length > 1)}
		<IconButton label="Back" onclick={() => browse(trail.slice(0, -1))}><ArrowLeft /></IconButton>
	{/if}
	{#if parentPath}
		<IconButton label="Up one level" title="Up one level" disabled={parentPath === folderPath} onclick={() => parentPath && browse([...trail, parentPath])}>
			<ArrowUp />
		</IconButton>
	{/if}
	<Menu items={shortcuts}>
		{#snippet trigger(props)}
			<Button {...props} variant="ghost" size="sm" disabled={!roots}>{creating ? 'Change location' : current ? 'Locations' : 'Project locations'}<CaretDown /></Button>
		{/snippet}
	</Menu>
	{#if !creating}
		<Button variant="primary" size="sm" disabled={!roots} onclick={start}><FolderPlus />New folder</Button>
	{/if}
</div>
{#if creating && current}
	<form onsubmit={(event) => {
		event.preventDefault();
		if (current) void open(current, folder);
	}}>
		<p>Create in <bdi>{current}</bdi></p>
		<TextField
			aria-label="Folder name"
			placeholder="Folder name"
			bind:value={folder}
			autocomplete="off"
			spellcheck={false}
			aria-invalid={!!error}
			oninput={() => (error = undefined)}
			{@attach (element) => element.focus()}
		/>
		{#if error || listing?.error}<p class="error" role="alert">{error || listing?.error}</p>{/if}
		<div class="actions">
			<Button type="button" variant="ghost" onclick={cancel}>Cancel</Button>
			<Button type="submit" variant="primary" disabled={busy || !folder.trim() || !listing || !!listing.error}>Create and open</Button>
		</div>
	</form>
	{#if directories.length}
		<ListLabel element="p">Choose a subfolder</ListLabel>
		<div class="list">
			{#each directories as path (path)}
				<ListItem element="button" onclick={() => browse([...trail, path])}>
					<FolderSimple /><span class="name">{name(path)}</span><CaretRight />
				</ListItem>
			{/each}
		</div>
	{/if}
{:else}
	{#if current}
		<div class="location">
			<bdi>{current}</bdi>
			<Button onclick={() => current && open(current)}>Open this folder</Button>
		</div>
	{/if}
	<Command.Root shouldFilter={false} loop>
		<Command.Input
			value={query}
			oninput={() => (error = undefined)}
			placeholder="Find a folder, or type a path"
			aria-invalid={error !== undefined}
			autocomplete="off"
			spellcheck={false}
		>
			{#snippet child({ props })}
				<TextField {...props} bind:value={query} data-autofocus {@attach (element) => { if (autofocus) element.focus(); }} />
			{/snippet}
		</Command.Input>
		{#if error || listing?.error}
			<p class="error" role="alert">{error || listing?.error}</p>
		{/if}
		<Command.List>
			{#snippet child({ props })}
				<div {...props} class="list">
					<Command.Viewport>
						{#if typed}
							<Command.Item value={`open:${typed}`} onSelect={() => open(typed)}>
								{#snippet child({ props })}
									<ListItem {...props}>Open <span class="path">{typed}</span></ListItem>
								{/snippet}
							</Command.Item>
						{/if}
						{#if !typed && !current && matches.length && !drives.includes(matches[0])}
							<ListLabel element="p">{#if shared}<span class="shared">Folders in <bdi>{shared}</bdi></span>{:else}Folders{/if}</ListLabel>
						{/if}
						{#each matches as path (path)}
							{#if !query && path === drives[0]}
								<ListLabel element="p">Local drives</ListLabel>
							{/if}
							<div class="row">
								<Command.Item value={path} onSelect={() => open(path)}>
									{#snippet child({ props })}
										<ListItem {...props} aria-label={path}>
											<FolderSimple aria-hidden="true" />
											<span class="name">{name(path)}</span>
											{#if !current && !shared && !drives.includes(path)}<span class="parent"><bdi>{dirname(path, host)}</bdi></span>{/if}
										</ListItem>
									{/snippet}
								</Command.Item>
								<IconButton label={`Browse ${name(path)}`} title="Browse subfolders" onkeydown={(event) => event.stopPropagation()} onclick={() => browse([...trail, path])}>
									<CaretRight />
								</IconButton>
							</div>
						{/each}
						{#if !typed && listing && !listing.error && !matches.length}
							<ListLabel element="p">{query ? 'No matching folder' : current ? 'No subfolders' : locations ? `No folders in ${locations}` : 'No Project locations'}</ListLabel>
						{/if}
					</Command.Viewport>
				</div>
			{/snippet}
		</Command.List>
	</Command.Root>
	{#if !current && !typed && listing?.directories.length === 0}
		<Button variant="link" onclick={onlocate}>Choose Project locations</Button>
	{/if}
{/if}

<style>
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		gap: var(--space-1);
	}

	.toolbar, .location, .actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.toolbar, .location {
		margin-bottom: var(--space-3);
	}

	.toolbar {
		gap: var(--space-1);
	}

	.toolbar > :global(.primary) {
		margin-left: auto;
	}

	.location {
		justify-content: space-between;
	}

	.shared, .location, p {
		overflow-wrap: anywhere;
	}

	p {
		margin: 0 0 var(--space-3);
	}

	.actions {
		margin-top: var(--space-3);
		justify-content: flex-end;
	}

	.error {
		margin: var(--space-1) 0 0;
		color: var(--ansi-1);
		font-size: var(--font-size-sm);
	}

	.list {
		max-height: min(24rem, 50dvh);
		margin-top: var(--space-2);
		overflow-y: auto;
	}

	.name, .path, .parent {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.name {
		margin-right: auto;
	}

	.parent {
		max-width: 50%;
		direction: rtl;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}
</style>
