<script lang="ts" module>
	import { disable, enable, notifications, type Notifications } from '#lib/push.ts';

	type Page = 'general' | 'projects' | 'appearance' | 'agents' | 'rigs' | 'clips' | 'browser' | 'cloud-hosts';

	let open = $state(false);
	let chosen = $state<Page>();
	let push = $state<Notifications>('unsupported');
	notifications().then((state) => (push = state));

	export function openSettings(page: Page) {
		chosen = page;
		open = true;
	}
</script>

<script lang="ts">
	import { agentNames, autoFetch, clips, commitInstructions, commitRig, edition, fontNames, hostName, modes, projectLocations, rigs, saveAutoFetch, saveCommitInstructions, saveCommitRig, saveEdition, saveHostName, saveModes, saveProjectLocations, saveUpdateCheck, themeLabel, updateCheck, type Agent, type FontRole } from '#lib/config.svelte.ts';
	import type { Device, WebsiteLevel } from '#lib/device.svelte.ts';
	import type { ReleaseState, Update } from '#lib/git.ts';
	import { ago } from '#lib/chat/sessions.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { supports } from '#lib/host-features.ts';
	import type { Edition } from '#lib/paths.ts';
	import { form } from '#lib/form.ts';
	import { colorScheme, selectScheme, type Scheme } from '#lib/scheme.svelte.ts';
	import { selectSidebarSide, sidebarPosition, type SidebarSide } from '#lib/sidebar.svelte.ts';
	import { selectSpinners, spinners, type SpinnerStyle } from '#lib/spinners.svelte.ts';
	import { themeBar, type Slot, type ThemeChoice } from '#lib/themes.svelte.ts';
	import { loadToolkit, ready, toolkit } from '#lib/toolkit.svelte.ts';
	import AgentSetup from '#lib/shell/AgentSetup.svelte';
	import ClipEditor from '#lib/shell/ClipEditor.svelte';
	import RigEditor from '#lib/shell/RigEditor.svelte';
	import FontSwitcher from '#lib/shell/FontSwitcher.svelte';
	import ThemeCards from '#lib/shell/ThemeCards.svelte';
	import ThemeSwitcher from '#lib/shell/ThemeSwitcher.svelte';
	import { defaultSizes, selectTextSize, typography } from '#lib/typography.svelte.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import NavList from '#lib/ui/NavList.svelte';
	import Segmented from '#lib/ui/Segmented.svelte';
	import Select from '#lib/ui/Select.svelte';
	import TextArea from '#lib/ui/TextArea.svelte';
	import TextField from '#lib/ui/TextField.svelte';
	import Toggle from '#lib/ui/Toggle.svelte';
	import type { Component } from 'svelte';
	import BookmarkSimple from '~icons/ph/bookmark-simple';
	import CaretLeft from '~icons/ph/caret-left';
	import CaretRight from '~icons/ph/caret-right';
	import Check from '~icons/ph/check-bold';
	import Cloud from '~icons/ph/cloud';
	import Copy from '~icons/ph/copy';
	import FolderSimple from '~icons/ph/folder-simple';
	import Gear from '~icons/ph/gear';
	import Globe from '~icons/ph/globe';
	import PaintBrush from '~icons/ph/paint-brush';
	import Robot from '~icons/ph/robot';
	import RocketLaunch from '~icons/ph/rocket-launch';
	import SlidersHorizontal from '~icons/ph/sliders-horizontal';
	import X from '~icons/ph/x';

	let { update, running, device, projectId, ondeletehost, onstageterminal }: { update?: Update; running?: { version: string; released: boolean }; device?: Device; projectId?: string; ondeletehost?: (id: string) => void; onstageterminal?: (terminalId: string) => void } = $props();

	const pushLabels = { off: 'Enable notifications', on: 'Disable notifications', blocked: 'Notifications blocked' };
	let pushPending = $state(false);
	let pushFailed = $state(false);
	const pushLabel = $derived(pushFailed ? `Retry ${push === 'on' ? 'disabling' : 'enabling'} notifications` : push === 'unsupported' ? '' : pushLabels[push]);

	async function notify() {
		if (pushPending) return;
		pushPending = true;
		pushFailed = false;
		try {
			push = await (push === 'on' ? disable() : enable());
		} catch {
			pushFailed = true;
		} finally {
			pushPending = false;
		}
	}

	type Listed = { id: string; createdAt: string; worktree?: { project: string; branch: string }; state?: 'awake' | 'asleep' | 'unreachable'; home: { name: string; own: boolean } };
	let hosts = $state<Listed[]>();
	let listError = $state<string>();
	let destroying = $state<string>();
	let foreign = $state<Listed>();

	async function loadHosts(signal?: AbortSignal) {
		try {
			const response = await fetch('/api/cloud-hosts', { signal });
			if (!response.ok) throw new Error(await response.text());
			const entries: Listed[] = await response.json();
			if (!signal?.aborted) { hosts = entries; listError = undefined; }
		} catch (error) {
			if (!signal?.aborted) listError = (error as Error).message;
		}
	}

	$effect(() => {
		if (!cloudSupported || !open || current !== 'cloud-hosts' || cloud?.cli !== 'ready') return;
		const controller = new AbortController();
		hosts = undefined;
		void loadHosts(controller.signal);
		return () => controller.abort();
	});

	async function destroyHost(item: Listed, confirmed = false) {
		if (item.home.own && item.worktree) {
			open = false;
			ondeletehost?.(item.id);
			return;
		}
		if (!item.home.own && !confirmed) { foreign = item; return; }
		destroying = item.id;
		try {
			const response = await fetch(`/api/cloud-hosts/${encodeURIComponent(item.id)}`, { method: 'DELETE' });
			if (!response.ok) throw new Error(await response.text());
			foreign = undefined;
			await loadHosts();
		} catch (error) {
			foreign = undefined;
			listError = (error as Error).message;
		} finally { destroying = undefined; }
	}

	const seenKey = 'stampede.update-seen';
	let seen = $state(storedSeen());
	let refusal = $state<string | null>(null);
	let editionRefusal = $state<string | null>(null);
	let commitRefusal = $state<string | null>(null);
	let modesRefusal = $state<string | null>(null);
	let fetchRefusal = $state<string | null>(null);
	let checkingNow = $state(false);
	let checkResult = $state('');
	let checkError = $state('');
	let checkRefusal = $state<string | null>(null);
	let locationRefusal = $state<string | null>(null);
	let savingLocations = $state(false);
	let newLocation = $state('');
	let locationField = $state<HTMLInputElement>();
	let confirming = $state(false);
	let sent = $state.raw<Update>();
	let editingRig = $state(false);
	let cloud = $state<{ cli: 'missing' | 'signed-out' | 'ready'; organization?: string; claudeToken: boolean }>();
	let cloudError = $state(false);
	let claudeToken = $state('');
	let replacingToken = $state(false);
	let savingToken = $state(false);
	let tokenRefusal = $state<string | null>(null);
	type BrowserStatus = {
		browseInstalled: boolean;
		browserName: string | null;
		browserOpened: boolean;
		extensionAdded: boolean;
		paired: boolean;
		browserId: string | null;
		storeUrl: string;
		installCommand: string;
	};
	let browser = $state<BrowserStatus>();
	let browserError = $state(false);
	let browserBusy = $state<'install' | 'open' | 'extension' | 'pair'>();
	let browserRefusal = $state<string | null>(null);
	let pairing = $state<{ code: string; instruction: string }>();
	let copiedCode = $state(false);

	async function loadBrowser(signal?: AbortSignal) {
		try {
			const response = await fetch('/api/stampede-browser', { signal });
			if (!response.ok) throw new Error();
			const status: BrowserStatus = await response.json();
			if (!signal?.aborted) {
				browser = status;
				browserError = false;
				if (status.paired) pairing = undefined;
			}
		} catch {
			if (!signal?.aborted) browserError = true;
		}
	}

	async function installBrowse() {
		browserBusy = 'install';
		browserRefusal = null;
		try {
			const response = await fetch('/api/stampede-browser/install', { method: 'POST' });
			if (!response.ok) throw new Error(await response.text());
			const { terminalId }: { terminalId: string } = await response.json();
			open = false;
			onstageterminal?.(terminalId);
		} catch (error) {
			browserRefusal = (error as Error).message;
		} finally {
			browserBusy = undefined;
		}
	}

	async function browserAction(action: 'open' | 'extension') {
		browserBusy = action;
		browserRefusal = null;
		try {
			const response = await fetch(`/api/stampede-browser/${action}`, { method: 'POST' });
			if (!response.ok) throw new Error(await response.text());
			browser = await response.json();
		} catch (error) {
			browserRefusal = (error as Error).message;
		} finally {
			browserBusy = undefined;
		}
	}

	async function pairBrowser() {
		browserBusy = 'pair';
		browserRefusal = null;
		copiedCode = false;
		try {
			const response = await fetch('/api/stampede-browser/pair', { method: 'POST' });
			if (!response.ok) throw new Error(await response.text());
			pairing = await response.json();
		} catch (error) {
			browserRefusal = (error as Error).message;
		} finally {
			browserBusy = undefined;
		}
	}

	type Grant = { owner: { project: string } | { chat: string }; name: string; website: string; level: WebsiteLevel };
	let grants = $state<Grant[]>();
	let grantRefusal = $state<string | null>(null);
	const levels: { value: WebsiteLevel; label: string }[] = [
		{ value: 'read', label: 'Reading' },
		{ value: 'act', label: 'Acting' }
	];
	const grantGroups = $derived.by(() => {
		const groups = new Map<string, { key: string; name: string; drawer: boolean; grants: Grant[] }>();
		for (const grant of grants ?? []) {
			const key = JSON.stringify(grant.owner);
			const group = groups.get(key) ?? { key, name: grant.name, drawer: 'chat' in grant.owner, grants: [] };
			group.grants.push(grant);
			groups.set(key, group);
		}
		return [...groups.values()];
	});

	async function loadGrants(signal?: AbortSignal) {
		try {
			const response = await fetch('/api/website-access', { signal });
			if (!response.ok) throw new Error();
			const listed: Grant[] = await response.json();
			if (!signal?.aborted) grants = listed;
		} catch {
			if (!signal?.aborted) grantRefusal = 'Could not load Website access.';
		}
	}

	async function changeGrant(grant: Grant, level: WebsiteLevel | null) {
		grantRefusal = null;
		if (level) grant.level = level;
		else grants = grants?.filter((other) => other !== grant);
		try {
			const response = await fetch('/api/website-access', {
				method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ owner: grant.owner, website: grant.website, level })
			});
			if (!response.ok) throw new Error(await response.text());
		} catch (error) {
			grantRefusal = (error as Error).message;
		}
		await loadGrants();
	}

	async function copyPairingCode() {
		if (!pairing) return;
		try {
			await navigator.clipboard.writeText(pairing.code);
			copiedCode = true;
		} catch {}
	}

	let docking: ThemeChoice | undefined;
	const agents = Object.keys(agentNames) as Agent[];
	const phone = $derived(form() === 'phone');
	const current = $derived(chosen ?? (phone ? undefined : 'general'));
	const source = $derived(update?.kind === 'source' ? update : undefined);
	const release = $derived(update?.kind === 'release' ? update : undefined);
	const shown = $derived(source?.head ?? release?.version);
	const unseen = $derived(shown !== undefined && shown !== seen);
	const applicable = $derived(release && ['available', 'refused', 'restored'].includes(release.state));
	const warned = $derived(!!release && (release.interrupts.length > 0 || release.endsTerminals));
	const progress: Partial<Record<ReleaseState, string>> = { downloading: 'Downloading…', verifying: 'Verifying…', swapping: 'Installing…', restarting: 'Restarting…' };
	const count = (total: number, noun: string) => `${total} ${noun}${total === 1 ? '' : 's'}`;
	const cloudSupported = $derived(supports(hostInfo(), 'cloud-hosts'));
	const allPages: { id: Page; label: string; icon: Component; summary: () => string }[] = [
		{ id: 'general', label: 'General', icon: SlidersHorizontal, summary: () => (update ? 'Update available' : (hostName() ?? 'Stampede')) },
		{ id: 'projects', label: 'Projects', icon: FolderSimple, summary: () => projectLocations().map(({ path }) => path).join(', ') || 'No locations' },
		{ id: 'appearance', label: 'Appearance', icon: PaintBrush, summary: () => themeLabel() },
		{ id: 'agents', label: 'Agents', icon: Robot, summary: () => { const agents = toolkit(); return agents ? `${agents.filter(ready).length} ready` : 'Setup, commit messages and modes'; } },
		{ id: 'rigs', label: 'Rigs', icon: RocketLaunch, summary: () => count(rigs().length, 'Rig') },
		{ id: 'clips', label: 'Clips', icon: BookmarkSimple, summary: () => count(clips().length, 'Clip') },
		{ id: 'browser', label: 'Browser', icon: Globe, summary: () => browser?.paired ? 'Ready' : 'Not set up' },
		{ id: 'cloud-hosts', label: 'Cloud Hosts', icon: Cloud, summary: () => cloud?.cli === 'ready' ? 'Ready' : 'Not set up' }
	];
	const pages = $derived(allPages.filter(({ id }) => id !== 'cloud-hosts' || cloudSupported));
	const page = $derived(pages.find(({ id }) => id === current));
	const roles: { role: FontRole; description: string }[] = [
		{ role: 'ui', description: 'Menus, buttons, tabs and labels.' },
		{ role: 'chat', description: 'Rendered markdown: chat messages, Epic briefs and markdown previews.' },
		{ role: 'code', description: 'The editor, terminals, file names, code blocks and inline code.' }
	];
	const sizes = Array.from({ length: 19 }, (_, index) => index + 10);
	const schemes: { value: Scheme; label: string }[] = [
		{ value: 'system', label: 'System' },
		{ value: 'light', label: 'Light' },
		{ value: 'dark', label: 'Dark' }
	];
	const themeSlots: { slot: Slot; label: string }[] = [
		{ slot: 'light', label: 'Light theme' },
		{ slot: 'dark', label: 'Dark theme' }
	];
	const spinnerStyles: { value: SpinnerStyle; label: string }[] = [
		{ value: 'custom', label: 'Custom' },
		{ value: 'standard', label: 'Standard' }
	];
	const editions: { value: Edition; label: string }[] = [
		{ value: 'stampede', label: 'Stampede' },
		{ value: 'work', label: 'Stampede Work' }
	];

	$effect(() => {
		if (!open || current !== 'general' || shown === undefined || shown === seen) return;
		seen = shown;
		try {
			localStorage.setItem(seenKey, seen);
		} catch {}
	});

	$effect(() => {
		if (!open) {
			checkResult = '';
			checkError = '';
			claudeToken = '';
			replacingToken = false;
			tokenRefusal = null;
			browserRefusal = null;
			pairing = undefined;
			copiedCode = false;
			return;
		}
		const controller = new AbortController();
		void loadBrowser(controller.signal);
		if (cloudSupported) {
			cloud = undefined;
			cloudError = false;
			fetch('/api/cloud', { signal: controller.signal }).then((response) => {
				if (!response.ok) throw new Error();
				return response.json();
			}).then((status) => {
				if (!controller.signal.aborted) cloud = status;
			}).catch(() => {
				if (!controller.signal.aborted) cloudError = true;
			});
		}
		return () => controller.abort();
	});

	$effect(() => {
		if (!open || current !== 'browser') return;
		const controller = new AbortController();
		const refresh = () => void loadBrowser(controller.signal);
		refresh();
		window.addEventListener('focus', refresh);
		const timer = pairing && !browser?.paired ? setInterval(refresh, 2000) : undefined;
		return () => {
			controller.abort();
			window.removeEventListener('focus', refresh);
			if (timer) clearInterval(timer);
		};
	});

	$effect(() => {
		if (!open || current !== 'browser') return;
		const controller = new AbortController();
		const refresh = () => void loadGrants(controller.signal);
		refresh();
		window.addEventListener('focus', refresh);
		return () => {
			controller.abort();
			window.removeEventListener('focus', refresh);
		};
	});

	async function saveClaudeToken(token: string | null) {
		savingToken = true;
		try {
			const response = await fetch('/api/cloud/claude-token', {
				method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(token)
			});
			if (!response.ok) throw new Error(await response.text());
			if (cloud) cloud.claudeToken = !!token;
			claudeToken = '';
			replacingToken = false;
			tokenRefusal = null;
		} catch (error) {
			tokenRefusal = (error as Error).message;
		} finally {
			savingToken = false;
		}
	}

	function storedSeen() {
		try {
			return localStorage.getItem(seenKey);
		} catch {
			return null;
		}
	}

	async function toggleMode(agent: Agent, input: HTMLInputElement) {
		const chosen = modes(agent).filter((mode) => (mode.value === input.value ? input.checked : mode.available));
		try {
			await saveModes(agent, chosen.map((mode) => mode.value));
			modesRefusal = null;
		} catch (error) {
			input.checked = !input.checked;
			modesRefusal = (error as Error).message;
		}
	}

	async function chooseAutoFetch(on: boolean) {
		try {
			await saveAutoFetch(on);
			fetchRefusal = null;
		} catch (error) {
			fetchRefusal = (error as Error).message;
		}
	}

	async function checkNow() {
		checkingNow = true;
		checkResult = '';
		checkError = '';
		try {
			const response = await fetch('/api/update-check', { method: 'POST' });
			if (!response.ok) throw new Error(await response.text());
			const version: string | null = await response.json();
			checkResult = version ? `Stampede ${version} is available.` : 'Stampede is up to date.';
		} catch (error) {
			checkError = (error as Error).message;
		} finally {
			checkingNow = false;
		}
	}

	async function chooseUpdateCheck(on: boolean) {
		try {
			await saveUpdateCheck(on);
			checkRefusal = null;
		} catch (error) {
			checkRefusal = (error as Error).message;
		}
	}

	function apply() {
		if (!release) return;
		confirming = false;
		sent = release;
		device?.send({ type: 'update.apply', version: release.version, endsTerminals: release.endsTerminals, interrupts: release.interrupts.map((chat) => chat.chatId) });
	}

	async function chooseCommitRig(name: string) {
		try {
			await saveCommitRig(name);
			commitRefusal = null;
		} catch (error) {
			commitRefusal = (error as Error).message;
		}
	}

	async function instruct(textarea: HTMLTextAreaElement) {
		try {
			await saveCommitInstructions(textarea.value);
			commitRefusal = null;
			textarea.value = commitInstructions();
		} catch (error) {
			commitRefusal = (error as Error).message;
		}
	}

	function dock(event: Event) {
		if (!docking) return;
		event.preventDefault();
		themeBar.choice = docking;
		docking = undefined;
	}

	async function locate(paths: string[]) {
		savingLocations = true;
		try {
			await saveProjectLocations(paths);
			locationRefusal = null;
			return true;
		} catch (error) {
			locationRefusal = (error as Error).message;
			return false;
		} finally {
			savingLocations = false;
		}
	}

	async function addLocation(event: SubmitEvent) {
		event.preventDefault();
		if (!(await locate([...projectLocations().map(({ path }) => path), newLocation.trim()]))) return;
		newLocation = '';
		locationField?.focus();
	}

	async function rename(input: HTMLInputElement) {
		try {
			await saveHostName(input.value.trim() || null);
			refusal = null;
			input.value = hostName() ?? '';
		} catch (error) {
			refusal = (error as Error).message;
		}
	}

	async function chooseEdition(value: Edition) {
		try {
			await saveEdition(value);
			editionRefusal = null;
		} catch (error) {
			editionRefusal = (error as Error).message;
		}
	}
</script>

{#snippet scope(everywhere: boolean)}
	{#if !everywhere}<span class="scope" title="Saved in this browser only; other settings apply on every device"><Badge tone="soft">This browser</Badge></span>{/if}
{/snippet}

<IconButton label={unseen ? 'Settings, Stampede update available' : 'Settings'} title={unseen ? 'Stampede update available' : undefined} aria-haspopup="dialog" aria-expanded={open} onclick={() => ((open = true), phone && (chosen = undefined))}>
	<span class="gear"><Gear />{#if unseen}<span class="dot"></span>{/if}</span>
</IconButton>
{#snippet sections()}
	<NavList aria-label="Settings sections">
		{#each pages as { id, label, icon: Icon, summary } (id)}
			<ListItem element="button" size="md" aria-current={current === id ? 'page' : undefined} onclick={() => (chosen = id)}>
				<span class="icon" class:current={current === id}><Icon /></span>
				<span class="title">{label}{#if phone}<small>{summary()}</small>{/if}</span>
				{#if phone}<span class="chevron"><CaretRight /></span>{/if}
			</ListItem>
		{/each}
	</NavList>
{/snippet}

<Dialog bind:open full={phone} wide fit title="Settings" nav={phone ? undefined : sections} heading={page?.label} oncloseautofocus={dock}>
	<div class="settings" class:phone>
		{#if phone && !current}
			<div class="sections">{@render sections()}</div>
		{:else if current}
			<div class="pane">
				{#if phone && !editingRig}
					<Button variant="link" aria-label="All settings" onclick={() => (chosen = undefined)}><CaretLeft /> Settings</Button>
					<h3>{page?.label}</h3>
				{/if}
				{#if current === 'general'}
					{#if source}
						<section class="group row update" aria-labelledby="update-label">
							<div class="text">
								<span class="label" id="update-label">Stampede update</span>
								<p>{source.pulled ? `Pulled ${count(source.behind, 'new commit')}. Run ./rebuild to apply them.` : `${count(source.behind, 'new commit')} on origin. Pull, then run ./rebuild.`}</p>
								<ul>
									{#each source.subjects as subject, index (index)}<li>{subject}</li>{/each}
									{#if source.behind > source.subjects.length}<li>and {source.behind - source.subjects.length} more</li>{/if}
								</ul>
							</div>
						</section>
					{:else if release}
						<section class="group update" aria-labelledby="update-label">
							<div class="row">
								<div class="text">
									<span class="label" id="update-label">Stampede update</span>
									<p>Stampede {release.version} is available.</p>
									{#if release.state === 'refused'}
										<p role="alert">The Update failed and nothing changed: {release.failure}</p>
									{:else if release.state === 'restored'}
										<p role="alert">Stampede {release.version} did not start, so the previous Release was put back: {release.failure}</p>
									{/if}
								</div>
								<div class="control">
									{#if applicable}
										<Button variant="primary" busy={sent === update} disabled={sent === update} onclick={() => (warned ? (confirming = true) : apply())}>Update</Button>
									{:else}
										<Loading label={progress[release.state] ?? ''} />
									{/if}
								</div>
							</div>
							<div class="entries" role="region" aria-label="What's new" tabindex="-1">
								{#each release.entries as entry (entry.version)}
									<section aria-labelledby="entry-{entry.version}">
										<span class="version" id="entry-{entry.version}">{entry.version}</span>
										<ul>{#each entry.notes as note, index (index)}<li>{note}</li>{/each}</ul>
									</section>
								{/each}
							</div>
						</section>
					{/if}
					<div class="group">
						{#if running}
							<div class="row">
								<div class="text">
									<span class="label">Stampede {running.version}{running.released ? '' : ' (source build)'}</span>
									{#if checkResult && !release}<p role="status">{checkResult}</p>{/if}
									{#if checkError}<p role="alert">{checkError}</p>{/if}
								</div>
								{#if running.released}
									<div class="control"><Button busy={checkingNow} disabled={checkingNow} onclick={checkNow}>Check now</Button></div>
								{/if}
							</div>
						{/if}
						<section class="row" aria-labelledby="host-name-label">
							<div class="text">
								<label id="host-name-label" for="host-name">Host name</label>{@render scope(true)}
								<p id="host-name-help">Names the installed app and windows. Installed apps pick up a new name within about a day.</p>
								{#if refusal}<p role="alert">{refusal}</p>{/if}
							</div>
							<div class="control wide"><TextField id="host-name" placeholder="Stampede" value={hostName() ?? ''} onchange={(event) => rename(event.currentTarget)} aria-describedby="host-name-help" /></div>
						</section>
						<section class="row" aria-labelledby="edition-label">
							<div class="text">
								<span class="label" id="edition-label">Edition</span>{@render scope(true)}
								<p id="edition-help">Stampede Work leaves out Terminals, language servers and the dev-server Browser.</p>
								{#if editionRefusal}<p role="alert">{editionRefusal}</p>{/if}
							</div>
							<div class="control">
								<Segmented aria-labelledby="edition-label" aria-describedby="edition-help" options={editions} bind:value={edition, chooseEdition} />
							</div>
						</section>
						<section class="row" aria-labelledby="sidebar-side-label">
							<div class="text">
								<label id="sidebar-side-label" for="sidebar-side">Sidebar position</label>{@render scope(false)}
								<p id="sidebar-side-help">Left or right of the tabs, including on phones.</p>
							</div>
							<div class="control">
								<Select id="sidebar-side" value={sidebarPosition.side} onchange={(event) => selectSidebarSide(event.currentTarget.value as SidebarSide)} aria-describedby="sidebar-side-help">
									<option value="left">Left</option>
									<option value="right">Right</option>
								</Select>
							</div>
						</section>
						{#if push !== 'unsupported'}
							<section class="row" aria-labelledby="notifications-label">
								<div class="text">
									<span class="label" id="notifications-label">Notifications</span>{@render scope(false)}
									<p id="notifications-help">Notifies this browser when a Tab needs attention and this browser isn't showing it.</p>
								</div>
								<div class="control">
									<Button disabled={pushPending || push === 'blocked'} onclick={notify} aria-describedby="notifications-help">{pushLabel}</Button>
								</div>
							</section>
						{/if}
						<section class="row" aria-labelledby="auto-fetch-label">
							<div class="text">
								<span class="label" id="auto-fetch-label">Check origin</span>{@render scope(true)}
								<p id="auto-fetch-help">Fetches each Project's origin every half hour and marks default branches a pull would fast-forward. Never pulls.</p>
								{#if fetchRefusal}<p role="alert">{fetchRefusal}</p>{/if}
							</div>
							<div class="control">
								<Toggle aria-labelledby="auto-fetch-label" aria-describedby="auto-fetch-help" bind:checked={autoFetch, chooseAutoFetch} />
							</div>
						</section>
						{#if running?.released}
							<section class="row" aria-labelledby="update-check-label">
								<div class="text">
									<span class="label" id="update-check-label">Check for Updates</span>{@render scope(true)}
									<p id="update-check-help">Looks for a newer Release every half hour while a device is connected. Never updates without your click.</p>
									{#if checkRefusal}<p role="alert">{checkRefusal}</p>{/if}
								</div>
								<div class="control">
									<Toggle aria-labelledby="update-check-label" aria-describedby="update-check-help" bind:checked={updateCheck, chooseUpdateCheck} />
								</div>
							</section>
						{/if}
					</div>
				{:else if current === 'projects'}
					<p class="lede">Open Project lists the folders inside each location. {@render scope(true)}</p>
					<div class="group">
						{#each projectLocations() as { path, found } (path)}
							<section class="row location" aria-label={path}>
								<div class="text">
									<span class="label">{path}</span>
									{#if !found}<p>Not found on this Host</p>{/if}
								</div>
								<IconButton label="Remove {path}" disabled={savingLocations} onclick={() => locate(projectLocations().map((other) => other.path).filter((other) => other !== path))}><X /></IconButton>
							</section>
						{/each}
						<form class="row location" onsubmit={addLocation}>
							<TextField aria-label="Folder path" placeholder="~/code" bind:value={newLocation} bind:ref={locationField} oninput={() => (locationRefusal = null)} autocapitalize="off" autocomplete="off" spellcheck={false} />
							<Button type="submit" disabled={savingLocations || !newLocation.trim()}>Add</Button>
						</form>
					</div>
					{#if locationRefusal}<p role="alert">{locationRefusal}</p>{/if}
				{:else if current === 'appearance'}
					<div class="group">
						<section class="row" aria-labelledby="scheme-label">
							<div class="text">
								<span class="label" id="scheme-label">Color scheme</span>{@render scope(false)}
								<p>System follows this device's light or dark setting.</p>
							</div>
							<div class="control">
								<Segmented aria-labelledby="scheme-label" options={schemes} bind:value={() => colorScheme.choice, selectScheme} />
							</div>
						</section>
						{#each themeSlots as { slot, label } (slot)}
							<section class="row" aria-labelledby="{slot}-theme-label">
								<div class="text">
									<span class="label" id="{slot}-theme-label">{label}</span>{@render scope(true)}
								</div>
								<div class="cards"><ThemeCards {slot} labelledby="{slot}-theme-label" /></div>
							</section>
						{/each}
						<section class="row" aria-labelledby="theme-label">
							<div class="text">
								<span class="label" id="theme-label">Ghostty themes</span>{@render scope(true)}
								<p>Use any Ghostty theme, one for light mode and one for dark. Saved: {themeLabel()}.</p>
							</div>
							<div class="control"><ThemeSwitcher onpreview={(choice) => ((docking = choice), (open = false))} /></div>
						</section>
						<section class="row" aria-labelledby="spinners-label">
							<div class="text">
								<span class="label" id="spinners-label">Spinners</span>{@render scope(false)}
								<p>Custom uses Stampede's dinosaurs. Standard uses the classic spinner, raised hand and dots.</p>
							</div>
							<div class="control">
								<Segmented aria-labelledby="spinners-label" options={spinnerStyles} bind:value={() => spinners.style, selectSpinners} />
							</div>
						</section>
					</div>
					<h4 id="fonts-label">Fonts</h4>
					<p class="lede">Fonts are saved on every device. Sizes are saved in this browser.</p>
					<section class="group" aria-labelledby="fonts-label">
						{#each roles as { role, description } (role)}
							<section class="row" aria-labelledby="{role}-font-label">
								<div class="text">
									<span class="label" id="{role}-font-label">{fontNames[role]}</span>
									<p>{description}</p>
								</div>
								<div class="control font">
									<FontSwitcher {role} />
									<Select aria-label="{fontNames[role]} size" value={typography[role] ?? ''} onchange={(event) => selectTextSize(role, event.currentTarget.value ? Number(event.currentTarget.value) : null)}>
										<option value="">Default · {defaultSizes[role][phone ? 'phone' : 'desktop']} px</option>
										{#each sizes as size (size)}<option value={size}>{size} px</option>{/each}
									</Select>
								</div>
							</section>
						{/each}
						<div class="preview" aria-label="Font preview">
							<span>Open Project · Commit · Settings</span>
							<span class="chat">The quick brown fox jumps over the lazy dog.</span>
							<code>const greeting = 'Hello, world!';</code>
						</div>
					</section>
				{:else if current === 'agents'}
					<div class="toolkit" {@attach () => void loadToolkit()}>
						{#if toolkit()}
							<AgentSetup agents={toolkit()!} onsetup={projectId && device ? (agent, step) => { device.send({ type: `setup.${step}`, agent, projectId }); open = false; } : undefined} />
						{/if}
						{#if !projectId}<p>Open a Project to install or sign in to an Agent.</p>{/if}
					</div>
					<div class="group">
						<section class="row" aria-labelledby="commit-rig-label">
							<div class="text">
								<label id="commit-rig-label" for="commit-rig">Commit messages</label>{@render scope(true)}
								<p id="commit-rig-help">The Rig that drafts commit messages from staged changes.</p>
							</div>
							<div class="control">
								<Select id="commit-rig" value={commitRig() ?? ''} disabled={!rigs().length} onchange={(event) => chooseCommitRig(event.currentTarget.value)} aria-describedby="commit-rig-help">
									{#each rigs() as rig (rig.name)}
										<option value={rig.name}>{rig.name}</option>
									{:else}
										<option value="">No Rigs</option>
									{/each}
								</Select>
							</div>
							<div class="field">
								<label for="commit-instructions">Instructions</label>
								<TextArea id="commit-instructions" rows={4} value={commitInstructions()} onchange={(event) => instruct(event.currentTarget)} aria-describedby="commit-instructions-help" />
								<p id="commit-instructions-help">The Rig reads only these, recent commit subjects and the staged diff: no tools, settings or AGENTS.md files (Codex still reads its AGENTS.md). Clear to restore the default.</p>
								{#if commitRefusal}<p role="alert">{commitRefusal}</p>{/if}
							</div>
						</section>
						<section class="row" aria-labelledby="modes-label">
							<div class="text">
								<span class="label" id="modes-label">Modes</span>{@render scope(true)}
								<p>Offered in each Chat's mode menu and /mode.</p>
							</div>
							<div class="field">
								{#each agents as agent (agent)}
									{@const offered = modes(agent)}
									<fieldset>
										<legend>{agentNames[agent]}</legend>
										{#each offered as mode (mode.value)}
											<label class="mode">
												<input type="checkbox" value={mode.value} checked={mode.available} disabled={mode.available && offered.filter((other) => other.available).length === 1} onchange={(event) => toggleMode(agent, event.currentTarget)} />
												<Check />
												<span>{mode.label}</span>
											</label>
										{/each}
									</fieldset>
								{/each}
								{#if modesRefusal}<p role="alert">{modesRefusal}</p>{/if}
							</div>
						</section>
					</div>
				{:else if current === 'browser'}
					<p class="lede">Agents share a Stampede-owned browser profile, leaving your everyday tabs and logins untouched. {@render scope(true)}</p>
					{#if browserRefusal}<p role="alert" class="browser-alert">{browserRefusal}</p>{/if}
					{#if browserError && !browser}<p role="alert" class="browser-alert">Could not check the Stampede browser.</p>{/if}
					<div class="group">
						<section class="row browser-step" aria-labelledby="browser-step-browse">
							<div class="text">
								<div class="step-head">
									<span class="label" id="browser-step-browse">1. Install Browse</span>
									{#if browser}
										{#if browser.browseInstalled}
											<span class="cloud-status"><span class="ready-dot"></span>Installed</span>
										{:else}
											<Badge tone="outline">Not installed</Badge>
										{/if}
									{/if}
								</div>
								<p>{browser?.browseInstalled ? 'OpenCode Browse is installed on this Host.' : 'Stages the OpenCode Browse installer in a Terminal without editing any Agent settings.'}</p>
							</div>
							<div class="control">
								<Button variant={browser && !browser.browseInstalled ? 'primary' : 'default'} busy={browserBusy === 'install'} disabled={!!browserBusy} onclick={installBrowse}>Install Browse</Button>
							</div>
						</section>
						<section class="row browser-step" aria-labelledby="browser-step-open">
							<div class="text">
								<div class="step-head">
									<span class="label" id="browser-step-open">2. Open Stampede browser</span>
									{#if browser}
										{#if !browser.browserName}
											<Badge tone="outline">Not found</Badge>
										{:else if browser.browserOpened}
											<span class="cloud-status"><span class="ready-dot"></span>Opened</span>
										{:else}
											<Badge tone="outline">Not opened</Badge>
										{/if}
									{/if}
								</div>
								{#if browser && !browser.browserName}
									<p role="alert">No Chrome or Edge browser was found. Install Google Chrome or Microsoft Edge, then try again.</p>
								{:else}
									<p>Launches {browser?.browserName ?? 'Chrome or Edge'} with Stampede's own profile. Sign in to websites and add extensions there.</p>
								{/if}
							</div>
							<div class="control">
								<Button variant={browser?.browseInstalled && browser.browserName && !browser.browserOpened ? 'primary' : 'default'} busy={browserBusy === 'open'} disabled={!!browserBusy || (!!browser && !browser.browserName)} onclick={() => browserAction('open')}>Open Stampede browser</Button>
							</div>
						</section>
						<section class="row browser-step" aria-labelledby="browser-step-extension">
							<div class="text">
								<div class="step-head">
									<span class="label" id="browser-step-extension">3. Add the extension</span>
									{#if browser}
										{#if browser.extensionAdded}
											<span class="cloud-status"><span class="ready-dot"></span>Added</span>
										{:else}
											<Badge tone="outline">Not added</Badge>
										{/if}
									{/if}
								</div>
								<p>{browser?.extensionAdded ? 'The OpenCode Browse extension is installed in the Stampede browser.' : 'Opens the OpenCode Browse extension page in the Stampede browser so you can add it from the Chrome Web Store.'}</p>
							</div>
							<div class="control">
								<Button variant={browser?.browseInstalled && browser.browserOpened && !browser.extensionAdded ? 'primary' : 'default'} busy={browserBusy === 'extension'} disabled={!!browserBusy || (!!browser && !browser.browserName)} onclick={() => browserAction('extension')}>Add the extension</Button>
							</div>
						</section>
						<section class="row browser-step" aria-labelledby="browser-step-pair">
							<div class="text">
								<div class="step-head">
									<span class="label" id="browser-step-pair">4. Pair</span>
									{#if browser}
										{#if browser.paired}
											<span class="cloud-status"><span class="ready-dot"></span>Paired</span>
										{:else}
											<Badge tone="outline">Not paired</Badge>
										{/if}
									{/if}
								</div>
								<p>{browser?.paired ? 'Paired with the Stampede browser. Agents can now use browser tools.' : 'Creates a one-time pairing code to connect the extension in the Stampede browser.'}</p>
							</div>
							<div class="control">
								<Button variant={browser?.browseInstalled && browser.extensionAdded && !browser.paired ? 'primary' : 'default'} busy={browserBusy === 'pair'} disabled={!!browserBusy || !browser?.browseInstalled} onclick={pairBrowser}>Pair</Button>
							</div>
							{#if pairing}
								<div class="field pairing">
									<div class="pairing-code">
										<code>{pairing.code}</code>
										<Button size="sm" onclick={copyPairingCode}><Copy />{copiedCode ? 'Copied' : 'Copy'}</Button>
									</div>
									<p>{pairing.instruction}</p>
								</div>
							{/if}
						</section>
					</div>
					<h4 id="website-access-label">Website access</h4>
					<p class="lede">Agents ask in the Chat before they use a new website. A grant limits where an Agent acts, not what it does on a website you allowed.</p>
					{#if grantRefusal}<p role="alert" class="browser-alert">{grantRefusal}</p>{/if}
					{#each grantGroups as group (group.key)}
						<section class="group grants" aria-label={group.name}>
							<div class="row owner">
								<span class="label">{group.name}</span>
								{#if group.drawer}<Badge tone="soft">Drawer Chat</Badge>{/if}
							</div>
							{#each group.grants as grant (grant.website)}
								<section class="row location" aria-label={grant.website}>
									<span class="text website">{grant.website}</span>
									<Segmented aria-label="Access to {grant.website}" options={levels} bind:value={() => grant.level, (level) => changeGrant(grant, level)} />
									<IconButton label="Revoke {grant.website}" onclick={() => changeGrant(grant, null)}><X /></IconButton>
								</section>
							{/each}
						</section>
					{:else}
						{#if grants}<div class="group"><p class="row none">No websites allowed yet.</p></div>{/if}
					{/each}
				{:else if cloudSupported && current === 'cloud-hosts'}
					{#if !phone}<p class="lede">A worktree can run on a Fly.io Sprite that is created for it and destroyed with it.</p>{/if}
					<div class="group">
						<section class="row" aria-labelledby="fly-label">
							<div class="text">
								<span class="label" id="fly-label">Fly.io</span>
								{#if cloud?.cli === 'ready'}
									<p>The <code>sprite</code> CLI, signed in to {cloud.organization}.</p>
								{:else if cloud?.cli === 'signed-out'}
									<p>The <code>sprite</code> CLI is installed but signed out. Run <code>sprite login</code>.</p>
								{:else if cloud?.cli === 'missing'}
									<p>Install the <code>sprite</code> CLI and sign in to use Cloud Hosts.</p>
								{:else if cloudError}
									<p>Could not check the <code>sprite</code> CLI.</p>
								{:else}
									<p>Checking the <code>sprite</code> CLI…</p>
								{/if}
							</div>
							{#if cloud?.cli === 'ready'}<span class="cloud-status"><span class="ready-dot"></span>Ready</span>{/if}
						</section>
						<section class="row" aria-labelledby="claude-login-label">
							<div class="text">
								<label id="claude-login-label" for="claude-token">Claude Code login</label>
								<p>Paste the token from <code>claude setup-token</code>. It is stored on this Host and never shown again.</p>
								{#if tokenRefusal}<p role="alert">{tokenRefusal}</p>{/if}
							</div>
							{#if cloud}
								<div class="control cloud-login">
									{#if cloud.claudeToken && !replacingToken}
										<TextField id="claude-token" type="password" value="" placeholder="••••••••••••" disabled />
										<Button onclick={() => (replacingToken = true)}>Replace</Button>
									{:else}
										<TextField id="claude-token" type="password" bind:value={claudeToken} placeholder="Token" autocomplete="off" spellcheck={false} disabled={savingToken} />
										<Button disabled={savingToken || !claudeToken.trim()} onclick={() => saveClaudeToken(claudeToken.trim())}>Save</Button>
										{#if replacingToken}<Button disabled={savingToken} onclick={() => saveClaudeToken(null)}>Clear</Button>{/if}
									{/if}
								</div>
							{/if}
						</section>
						<section class="row" aria-labelledby="automatic-logins-label">
							<div class="text">
								<span id="automatic-logins-label" class="label">Codex and GitHub logins</span>
								<p>Copied from this Host each time a Cloud Host is created.</p>
							</div>
							<Badge tone="outline">Automatic</Badge>
						</section>
					</div>
					{#if cloud?.cli === 'ready'}
						<h4>Cloud Hosts on Fly.io</h4>
						{#if listError}<p role="alert">{listError}</p>{/if}
						<div class="group">
							{#each hosts ?? [] as item (item.id)}
								<section class="row cloud-host">
									<div class="text">
										<span class="label">{item.worktree?.branch ?? item.id}</span>
										<p class:waiting={!item.worktree}>{item.worktree?.project ?? 'No worktree uses it'}{item.state ? ` · ${item.state}` : ''} · created {ago(Date.parse(item.createdAt))}</p>
										{#if !item.home.own}<p>{item.home.name}</p>{/if}
									</div>
									<Button variant="danger" size="sm" disabled={!!destroying} onclick={() => destroyHost(item)}>Destroy</Button>
								</section>
							{:else}
								<p class="row">{hosts ? 'No Cloud Hosts' : listError ? 'Could not list Cloud Hosts' : 'Listing Cloud Hosts…'}</p>
							{/each}
						</div>
					{/if}
				{:else if current === 'rigs'}
					<section aria-label="Rigs">
						{#if !editingRig}
							<p class="lede">Starting settings for new chats. Order sets the Ctrl ⇧ shortcuts. {@render scope(true)}</p>
						{/if}
						{#if open}<RigEditor bind:editing={editingRig} />{/if}
					</section>
				{:else}
					<section aria-label="Clips">
						<p class="lede">Text to reuse in any Composer: type ; and a Clip's name to insert it, then edit before sending. {@render scope(true)}</p>
						<div class="group padded">{#if open}<ClipEditor />{/if}</div>
					</section>
				{/if}
			</div>
		{/if}
	</div>
</Dialog>
<Dialog bind:open={() => confirming && !!applicable, (open) => (confirming = open)} title="Update Stampede?" description={release && `Updating to Stampede ${release.version} restarts this Host.`}>
	{#if release?.interrupts.length}
		<p>These working Chats stop mid-turn:</p>
		<ul class="interrupts">{#each release.interrupts as chat (chat.chatId)}<li>{chat.title}</li>{/each}</ul>
	{/if}
	{#if release?.endsTerminals}
		<p class="ending">Running Terminals and Chats will end. Terminals come back as Ended Terminals, and Chats as Sessions you can resume.</p>
	{/if}
	{#snippet actions()}
		<Button onclick={() => (confirming = false)}>Cancel</Button>
		<Button variant="primary" onclick={apply}>Update</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={() => !!foreign, (open) => !open && (foreign = undefined)} title="Destroy Cloud Host?" description={foreign && `${foreign.id} was made by ${foreign.home.name}. Destroy it anyway?`}>
	{#snippet actions()}
		<Button disabled={!!destroying} onclick={() => (foreign = undefined)}>Cancel</Button>
		<Button variant="danger" disabled={!!destroying} onclick={() => foreign && destroyHost(foreign, true)}>Destroy</Button>
	{/snippet}
</Dialog>

<style>
	.cloud-host,
	.row.location {
		flex-wrap: nowrap;
		gap: var(--space-3);
	}
	.cloud-host .text,
	.location .text {
		overflow-wrap: anywhere;
	}
	.waiting {
		color: var(--status-waiting);
	}

	.settings {
		display: flex;
		flex: 1;
		flex-direction: column;
		min-height: 0;
	}

	.sections {
		flex: 1;
		padding: var(--space-2) var(--space-4);
	}

	.icon {
		display: inline-flex;
		flex: none;
		font-size: var(--font-size-lg);
	}

	.icon.current {
		color: var(--accent);
	}

	.title {
		display: grid;
		flex: 1;
		min-width: 0;
	}

	.title small {
		overflow: hidden;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		font-weight: normal;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.pane {
		flex: 1;
		min-width: 0;
		min-height: 0;
		padding: 0 var(--space-6) calc(var(--space-6) + var(--space-2));
		overflow: auto;
		mask-image: linear-gradient(#000 calc(100% - var(--space-6)), transparent);
	}

	h3 {
		margin: var(--space-1) 0 var(--space-4);
		font-size: var(--font-size-xl);
	}

	h4 {
		margin: var(--space-6) 0 var(--space-3);
		font-size: var(--font-size-md);
	}

	.lede {
		margin: calc(-1 * var(--space-2)) 0 var(--space-4);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		line-height: 1.5;
	}

	.lede:first-child {
		margin-top: 0;
	}

	.toolkit {
		display: flex;
		flex-direction: column;
		gap: var(--space-2);
		margin-bottom: var(--space-4);
	}

	.toolkit p {
		margin: 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.group {
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-lg);
		background: var(--card);
	}

	.update {
		margin-bottom: var(--space-4);
	}

	.entries {
		display: grid;
		gap: var(--space-3);
		max-height: 12lh;
		padding: var(--space-4);
		border-top: var(--border-width) solid var(--border);
		overflow: auto;
		overscroll-behavior: contain;
	}

	.version {
		font-size: var(--font-size-sm);
		font-weight: 600;
	}

	.entries ul {
		margin-top: var(--space-1);
	}

	ul {
		margin: var(--space-2) 0 0;
		padding-left: 1.2em;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		line-height: 1.5;
	}

	.gear {
		position: relative;
		display: inline-grid;
	}

	.dot {
		position: absolute;
		top: -1px;
		right: -2px;
		width: 6px;
		height: 6px;
		border-radius: 50%;
		background: var(--accent);
	}

	.padded {
		padding: var(--space-4);
	}

	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-3) calc(2 * var(--space-6));
		padding: var(--space-4);
	}

	.row + .row {
		border-top: var(--border-width) solid var(--border);
	}

	.text {
		flex: 1 1 14rem;
		min-width: 0;
	}

	.text label,
	.label {
		font-weight: 600;
	}

	p {
		margin: var(--space-1) 0 0;
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		line-height: 1.5;
	}

	[role='alert'] {
		color: var(--ansi-1);
	}

	.scope {
		margin-left: var(--space-2);
		color: var(--muted-fg);
		font-weight: 400;
		vertical-align: middle;
	}

	.cloud-status {
		display: inline-flex;
		align-items: center;
		gap: var(--space-2);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
	}

	.ready-dot {
		width: var(--space-2);
		height: var(--space-2);
		border-radius: var(--radius-pill);
		background: var(--status-done);
	}

	.grants + .grants {
		margin-top: var(--space-3);
	}

	.owner {
		justify-content: flex-start;
		gap: var(--space-2);
		padding-block: var(--space-3);
		background: var(--surface-2);
		border-radius: var(--radius-lg) var(--radius-lg) 0 0;
	}

	.owner .label {
		overflow-wrap: anywhere;
	}

	.none {
		margin: 0;
	}

	.step-head {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2);
	}

	.browser-alert {
		margin: 0 0 var(--space-3);
	}

	.pairing {
		padding: var(--space-3) var(--space-4);
		border: var(--border-width) solid var(--border);
		border-radius: var(--radius-md);
		background: var(--plane);
	}

	.pairing-code {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-3);
	}

	.pairing-code code {
		font-size: var(--font-size-lg);
		font-weight: 600;
		letter-spacing: 0.08em;
	}

	.control {
		display: flex;
		justify-content: flex-end;
		box-sizing: border-box;
		flex: 0 1 15rem;
		min-width: 0;
		max-width: 100%;
		margin-left: auto;
	}

	.cloud-login {
		display: flex;
		gap: var(--space-2);
		align-items: center;
	}

	.cards {
		flex: 1 1 100%;
		max-width: 36rem;
	}

	.font {
		flex-basis: 21rem;
		gap: var(--space-2);
	}

	.control > :global(.select),
	.control:not(.font) > :global(button) {
		width: auto;
		max-width: 100%;
	}

	.font > :global(.select) {
		flex: none;
	}

	.field {
		display: grid;
		flex-basis: 100%;
		gap: var(--space-2);
		min-width: 0;
	}

	.field > label {
		font-size: var(--font-size-sm);
		font-weight: 600;
	}

	fieldset {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
		margin: var(--space-2) 0 0;
		padding: 0;
		border: none;
	}

	legend {
		margin-bottom: var(--space-2);
		padding: 0;
		font-size: var(--font-size-sm);
		font-weight: 600;
	}

	.mode {
		position: relative;
		display: inline-flex;
		align-items: center;
		gap: var(--space-1);
		min-height: var(--target-min);
		padding: 0 var(--space-3);
		border: var(--border-width) solid var(--border-strong);
		border-radius: var(--radius-pill);
		color: var(--muted-fg);
		cursor: pointer;
		transition:
			background var(--dur-fast),
			border-color var(--dur-fast),
			color var(--dur-fast);
	}

	.mode span::first-letter {
		text-transform: uppercase;
	}

	.mode input {
		position: absolute;
		inset: 0;
		margin: 0;
		opacity: 0;
		cursor: inherit;
	}

	.mode > :global(svg) {
		display: none;
		font-size: 0.85em;
	}

	.mode:has(input:checked) {
		border-color: var(--selected-border);
		background: var(--selected-bg);
		color: var(--color-fg);
	}

	.mode:has(input:checked) > :global(svg) {
		display: inline;
		color: var(--accent);
	}

	.mode:has(input:disabled) {
		cursor: default;
		opacity: 0.7;
	}

	.mode:hover:has(input:enabled) {
		border-color: var(--accent);
	}

	.mode:has(input:focus-visible) {
		outline: var(--focus-ring);
		outline-offset: var(--focus-offset);
	}

	.preview {
		display: grid;
		gap: var(--space-2);
		margin: 0 var(--space-4) var(--space-4);
		padding: var(--space-3) var(--space-4);
		border-radius: var(--radius-md);
		background: var(--plane);
		line-height: 1.5;
		overflow-wrap: anywhere;
	}

	.chat {
		font-family: var(--font-chat);
		font-size: var(--font-size-chat);
	}

	code {
		font-family: var(--font-mono);
		font-size: var(--font-size-code);
	}

	.phone .icon {
		display: grid;
		place-items: center;
		width: 2em;
		height: 2em;
		border-radius: var(--radius-md);
		background: color-mix(in oklab, var(--accent) 16%, var(--surface-2));
		color: var(--accent);
	}

	.chevron {
		display: inline-flex;
		color: var(--muted-fg);
	}

	.phone .pane {
		flex: 1;
		padding: 0 var(--space-4) var(--space-6);
	}

	.phone .row {
		gap: var(--space-3) var(--space-6);
	}

	.phone .control {
		flex: none;
	}

	.phone .wide {
		flex-basis: 100%;
	}

	.phone .browser-step {
		flex-direction: column;
		align-items: stretch;
	}

	.phone .browser-step .text {
		flex: none;
	}

	.phone .browser-step .control {
		justify-content: flex-start;
		margin-left: 0;
	}
</style>
