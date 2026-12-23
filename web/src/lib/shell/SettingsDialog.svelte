<script lang="ts">
	import { disable, enable } from '#lib/push.ts';
	import { agentNames, autoFetch, clips, commitInstructions, commitRig, edition, fontNames, hostName, iconSettings, modes, projectLocations, rigs, saveAutoFetch, saveCommitInstructions, saveCommitRig, saveEdition, saveHostName, saveIconSetting, saveModes, saveProjectLocations, saveUpdateCheck, themeLabel, updateCheck, type Agent, type FontRole } from '#lib/config.svelte.ts';
	import type { Device, WebsiteLevel } from '#lib/device.svelte.ts';
	import type { ReleaseState, Update } from '#lib/git.ts';
	import { ago } from '#lib/chat/sessions.ts';
	import { hostInfo } from '#lib/host-info.svelte.ts';
	import { supports } from '#lib/host-features.ts';
	import type { Edition } from '#lib/paths.ts';
	import { form } from '#lib/form.ts';
	import { colorScheme, selectScheme, type Scheme } from '#lib/scheme.svelte.ts';
	import { finePointer, listDensity, selectCompactLists, selectPlacement, selectSidebarSide, sidebarPosition, tabPlacement, type Placement, type SidebarSide } from '#lib/sidebar.svelte.ts';
	import { themeBar, type Slot, type ThemeChoice } from '#lib/themes.svelte.ts';
	import WorkAgents from '#lib/shell/WorkAgents.svelte';
	import { checkToolkit, loadToolkit, phaseLabels, ready, setUp, setupBusy, setupError, stampedeReplacing, toolkit, underway } from '#lib/toolkit.svelte.ts';
	import AgentSetup from '#lib/shell/AgentSetup.svelte';
	import ClipEditor from '#lib/shell/ClipEditor.svelte';
	import RigEditor from '#lib/shell/RigEditor.svelte';
	import FontSwitcher from '#lib/shell/FontSwitcher.svelte';
	import ThemeCards from '#lib/shell/ThemeCards.svelte';
	import ThemeSwitcher from '#lib/shell/ThemeSwitcher.svelte';
	import { markUpdateSeen, settingsState, syncPush, type Page } from '#lib/shell/settings-state.svelte.ts';
	import { defaultSizes, selectTextSize, typography } from '#lib/typography.svelte.ts';
	import Badge from '#lib/ui/Badge.svelte';
	import Button from '#lib/ui/Button.svelte';
	import Dialog from '#lib/ui/Dialog.svelte';
	import IconButton from '#lib/ui/IconButton.svelte';
	import ListItem from '#lib/ui/ListItem.svelte';
	import Loading from '#lib/ui/Loading.svelte';
	import NavList from '#lib/ui/NavList.svelte';
	import ProgressLine from '#lib/ui/ProgressLine.svelte';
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
	import Globe from '~icons/ph/globe';
	import PaintBrush from '~icons/ph/paint-brush';
	import Robot from '~icons/ph/robot';
	import RocketLaunch from '~icons/ph/rocket-launch';
	import SlidersHorizontal from '~icons/ph/sliders-horizontal';
	import X from '~icons/ph/x';

	let { open = $bindable(false), chosen = $bindable<Page | undefined>(undefined), update, running, device, projectId, ondeletehost, onstageterminal }: { open?: boolean; chosen?: Page; update?: Update; running?: { version: string; released: boolean; bundled?: boolean }; device?: Device; projectId?: string; ondeletehost?: (id: string) => void; onstageterminal?: (terminalId: string) => void } = $props();

	syncPush();
	const pushLabels = { off: 'Enable notifications', on: 'Disable notifications', blocked: 'Notifications blocked' };
	let pushPending = $state(false);
	let pushFailed = $state(false);
	const pushLabel = $derived(pushFailed ? `Retry ${settingsState.push === 'on' ? 'disabling' : 'enabling'} notifications` : settingsState.push === 'unsupported' ? '' : pushLabels[settingsState.push]);

	async function notify() {
		if (pushPending) return;
		pushPending = true;
		pushFailed = false;
		try {
			settingsState.push = await (settingsState.push === 'on' ? disable() : enable());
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
		if (!cloudSupported || !open || current !== 'cloud-hosts' || cloud?.access !== 'ready') return;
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

	let refusal = $state<string | null>(null);
	let editionRefusal = $state<string | null>(null);
	let iconRefusal = $state('');
	let savingIcon = $state(false);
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
	let reporting = $state(false);
	let sent = $state.raw<Update>();
	let editingRig = $state(false);
	let cloud = $state<{ access: 'unset' | 'refused' | 'ready'; organization?: string; reason?: string; claudeToken: boolean }>();
	let savingOrganization = $state(false);
	let organizationRefusal = $state<string | null>(null);
	let cloudError = $state(false);
	let claudeToken = $state('');
	let replacingToken = $state(false);
	let savingToken = $state(false);
	let tokenRefusal = $state<string | null>(null);
	type BrowserStatus = {
		browseInstalled: boolean;
		browserName: string | null;
		extensionAdded: boolean;
		paired: boolean;
		storeUrl: string;
		remotes: { name: string; paired: boolean }[];
		defaultBrowser: string | null;
		remoteRefusal: string | null;
	};
	type BrowserResponses = {
		setup: BrowserStatus;
		open: BrowserStatus;
		extension: BrowserStatus;
		pair: { code: string; instruction: string; opened: boolean };
		install: { terminalId: string };
	};
	type BrowserAction = keyof BrowserResponses;
	let browser = $state<BrowserStatus>();
	let browserError = $state(false);
	let browserBusy = $state<BrowserAction>();
	let browserRefusal = $state<string | null>(null);
	let waitingForExtension = $state(false);
	let pairing = $state<BrowserResponses['pair']>();
	let showCode = $state(false);
	let copiedCode = $state(false);
	let browserRequest: AbortController | undefined;
	const setupLabel = $derived.by(() => {
		if (browserBusy === 'setup') return 'Installing…';
		if (browserBusy === 'extension') return 'Opening store…';
		if (browserBusy === 'pair') return 'Connecting…';
		if (!browser?.browseInstalled) return 'Install and set up';
		return browser.extensionAdded ? 'Connect browser' : 'Add extension';
	});

	async function loadBrowser(signal?: AbortSignal) {
		try {
			const response = await fetch('/api/stampede-browser', { signal });
			if (!response.ok) throw new Error();
			const status: BrowserStatus = await response.json();
			if (signal?.aborted || browserBusy) return;
			browser = status;
			browserError = false;
			if (remotePairing && status.remotes.some((remote) => remote.paired && remote.name === remotePairing?.name)) {
				remotePairing = undefined;
				remoteName = thisBrowser.name;
			} else if (remotePairing && status.remoteRefusal) {
				remoteRefusal = status.remoteRefusal;
				remotePairing = undefined;
			}
			if (status.paired) {
				waitingForExtension = false;
				pairing = undefined;
				browserRefusal = null;
			} else if (waitingForExtension && status.extensionAdded) {
				void browserAction('pair');
			}
		} catch {
			if (!signal?.aborted) browserError = true;
		}
	}

	async function browserAction(action: BrowserAction) {
		if (browserBusy) return;
		browserRequest = new AbortController();
		const { signal } = browserRequest;
		browserRefusal = null;
		waitingForExtension = false;
		pairing = undefined;
		copiedCode = false;
		async function run<T extends BrowserAction>(step: T): Promise<BrowserResponses[T]> {
			browserBusy = step;
			const response = await fetch(`/api/stampede-browser/${step}`, { method: 'POST', signal });
			if (!response.ok) throw new Error(await response.text());
			const result = await response.json();
			signal.throwIfAborted();
			return result;
		}
		try {
			if (action === 'install') {
				const { terminalId } = await run('install');
				open = false;
				onstageterminal?.(terminalId);
				return;
			}
			if (action === 'open') {
				browser = await run('open');
				return;
			}
			if (action === 'setup' && !browser?.browseInstalled) browser = await run('setup');
			if (browser?.paired) return;
			if (action !== 'pair' && !browser?.extensionAdded) {
				browser = await run('extension');
				if (!browser?.extensionAdded) {
					waitingForExtension = true;
					return;
				}
				if (browser.paired) return;
			}
			pairing = await run('pair');
			showCode = !pairing.opened;
		} catch (error) {
			if (!signal.aborted) browserRefusal = (error as Error).message;
		} finally {
			if (!signal.aborted) browserBusy = undefined;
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

	type UserAgentData = { brands: { brand: string }[]; mobile: boolean; platform: string };
	const thisBrowser = (() => {
		const data = (navigator as Navigator & { userAgentData?: UserAgentData }).userAgentData;
		const brand = data?.brands.some(({ brand }) => brand === 'Microsoft Edge') ? 'Edge' : 'Chrome';
		const platform = data?.platform === 'macOS' ? 'Mac' : data?.platform;
		return {
			addable: !!data && !data.mobile && data.brands.some(({ brand }) => brand === 'Chromium'),
			name: platform ? `${brand} on ${platform}` : brand
		};
	})();
	let remoteName = $state(thisBrowser.name);
	let remotePairing = $state<{ id: string; name: string; code: string; address: string }>();
	let remoteBusy = $state(false);
	let remoteRefusal = $state<string | null>(null);
	let copiedRemote = $state<'address' | 'code'>();
	const browserNames = $derived(browser ? [...(browser.paired ? ['Host'] : []), ...browser.remotes.filter((remote) => remote.paired).map((remote) => remote.name)] : []);

	async function changeBrowsers(path: string, init: RequestInit) {
		remoteRefusal = null;
		try {
			const response = await fetch(`/api/stampede-browser/${path}`, init);
			if (!response.ok) throw new Error(await response.text());
			return await response.json();
		} catch (error) {
			remoteRefusal = (error as Error).message;
		}
	}

	async function addRemote() {
		remoteBusy = true;
		copiedRemote = undefined;
		const name = remoteName.trim();
		if (!browser?.browseInstalled) browser = (await changeBrowsers('setup', { method: 'POST' })) ?? browser;
		const pairing = open && current === 'browser' && browser?.browseInstalled && (await changeBrowsers('remote', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name }) }));
		if (pairing) {
			if (open && current === 'browser') remotePairing = { name, ...pairing };
			else await cancelRemote(pairing.id);
		}
		remoteBusy = false;
	}

	async function cancelRemote(id: string) {
		remoteBusy = true;
		const status = await changeBrowsers('remote', {
			method: 'DELETE',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify({ id }),
			keepalive: true
		});
		if (status) {
			browser = status;
			if (remotePairing?.id === id) remotePairing = undefined;
		}
		remoteBusy = false;
	}

	async function removeRemote(name: string) {
		browser = (await changeBrowsers(`remote/${encodeURIComponent(name)}`, { method: 'DELETE' })) ?? browser;
	}

	async function chooseDefaultBrowser(name: string) {
		browser = (await changeBrowsers('default', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name }) })) ?? browser;
	}

	async function copyRemote(part: 'address' | 'code') {
		if (!remotePairing) return;
		try {
			await navigator.clipboard.writeText(remotePairing[part]);
			copiedRemote = part;
		} catch {
			remoteRefusal = 'Clipboard unavailable. Select the text to copy it.';
		}
	}

	async function copyPairingCode() {
		if (!pairing) return;
		try {
			await navigator.clipboard.writeText(pairing.code);
			copiedCode = true;
			browserRefusal = null;
		} catch {
			browserRefusal = 'Clipboard unavailable. Select the code to copy it.';
		}
	}

	let docking: ThemeChoice | undefined;
	const agents = Object.keys(agentNames) as Agent[];
	const phone = $derived(form() === 'phone');
	const current = $derived(chosen ?? (phone ? undefined : 'general'));
	const source = $derived(update?.kind === 'source' ? update : undefined);
	const release = $derived(update?.kind === 'release' ? update : undefined);
	const work = $derived(hostInfo().edition === 'work');
	const installed = $derived(toolkit()?.filter((entry) => entry.installed && entry.work) ?? []);
	const updates = $derived(installed.filter((entry) => entry.work?.update));
	const startable = $derived(updates.filter((entry) => !entry.work?.phase));
	const busy = $derived(setupBusy() || checkingNow);
	const shown = $derived([source?.head ?? release?.version, ...updates.map((entry) => entry.agent + entry.work?.update)].filter(Boolean).join('/') || undefined);
	const applicable = $derived(release && ['available', 'refused', 'restored'].includes(release.state));
	const warned = $derived(!!release && (release.interrupts.length > 0 || release.endsTerminals));
	const includeHost = $derived(applicable && !warned ? release?.version : undefined);
	const replacing = $derived(stampedeReplacing());
	const agentsBusy = $derived(installed.some((entry) => entry.work?.phase));
	const updating = $derived(agentsBusy || !!release && !applicable);
	const progress: Partial<Record<ReleaseState, string>> = { queued: 'Queued', waiting: 'Waiting for Chats to finish…', starting: 'Starting…', downloading: 'Downloading…', verifying: 'Verifying…', swapping: 'Installing…', restarting: 'Restarting…' };
	const count = (total: number, noun: string) => `${total} ${noun}${total === 1 ? '' : 's'}`;
	const cloudSupported = $derived(supports(hostInfo(), 'cloud-hosts'));
	const allPages: { id: Page; label: string; icon: Component; summary: () => string }[] = [
		{ id: 'general', label: 'General', icon: SlidersHorizontal, summary: () => (updating ? 'Updating…' : update || updates.length ? 'Update available' : (hostName() ?? 'Stampede')) },
		{ id: 'projects', label: 'Projects', icon: FolderSimple, summary: () => projectLocations().map(({ path }) => path).join(', ') || 'No locations' },
		{ id: 'appearance', label: 'Appearance', icon: PaintBrush, summary: () => themeLabel() },
		{ id: 'agents', label: 'Agents', icon: Robot, summary: () => { const agents = toolkit(); return agents ? `${agents.filter(ready).length} ready` : 'Setup, commit messages and modes'; } },
		{ id: 'rigs', label: 'Rigs', icon: RocketLaunch, summary: () => count(rigs().length, 'Rig') },
		{ id: 'clips', label: 'Clips', icon: BookmarkSimple, summary: () => count(clips().length, 'Clip') },
		{ id: 'browser', label: 'Browser', icon: Globe, summary: () => browser?.paired ? 'Ready' : 'Not set up' },
		{ id: 'cloud-hosts', label: 'Cloud Hosts', icon: Cloud, summary: () => cloud?.access === 'ready' ? 'Ready' : 'Not set up' }
	];
	const pages = $derived(allPages.filter(({ id }) => id !== 'cloud-hosts' || cloudSupported));
	const page = $derived(pages.find(({ id }) => id === current));
	const roles: { role: FontRole; description: string }[] = [
		{ role: 'ui', description: 'Menus, buttons, tabs and labels.' },
		{ role: 'chat', description: 'Rendered markdown: chat messages, Epic briefs and markdown previews.' },
		{ role: 'code', description: 'The editor, terminals, file names, code blocks and inline code.' }
	];
	const sizes = Array.from({ length: 19 }, (_, index) => index + 10);
	const placements: { value: Placement; label: string }[] = $derived([{ value: 'top', label: phone ? 'Bottom' : 'Top' }, { value: 'rail', label: 'Project rail' }, { value: 'both', label: 'Both' }]);
	const schemes: { value: Scheme; label: string }[] = [
		{ value: 'system', label: 'System' },
		{ value: 'light', label: 'Light' },
		{ value: 'dark', label: 'Dark' }
	];
	const themeSlots: { slot: Slot; label: string }[] = [
		{ slot: 'light', label: 'Light theme' },
		{ slot: 'dark', label: 'Dark theme' }
	];
	const editions: { value: Edition; label: string }[] = [
		{ value: 'stampede', label: 'Stampede' },
		{ value: 'work', label: 'Stampede Work' }
	];

	$effect(() => {
		if (!open || current !== 'general' || shown === undefined || shown === settingsState.seen) return;
		markUpdateSeen(shown);
	});

	$effect(() => {
		if (!open) {
			reporting = false;
			checkResult = '';
			checkError = '';
			claudeToken = '';
			replacingToken = false;
			tokenRefusal = null;
			organizationRefusal = null;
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
		return () => {
			controller.abort();
			window.removeEventListener('focus', refresh);
			browserRequest?.abort();
			browserBusy = undefined;
			waitingForExtension = false;
			pairing = undefined;
			browserRefusal = null;
			if (remotePairing) void cancelRemote(remotePairing.id);
			remotePairing = undefined;
			remoteRefusal = null;
		};
	});

	$effect(() => {
		if (!remotePairing) return;
		const controller = new AbortController();
		const timer = setInterval(() => void loadBrowser(controller.signal), 2000);
		return () => {
			controller.abort();
			clearInterval(timer);
		};
	});

	$effect(() => {
		if (!waitingForExtension && !pairing) return;
		const controller = new AbortController();
		let timer: ReturnType<typeof setTimeout>;
		const poll = async () => {
			await loadBrowser(controller.signal);
			if (!controller.signal.aborted) timer = setTimeout(poll, 2000);
		};
		timer = setTimeout(poll, 1500);
		const fallback = pairing && setTimeout(() => (showCode = true), 8000);
		const expiry = setTimeout(() => {
			browserRefusal = pairing ? 'Pairing code expired. Try pairing again.' : 'Setup paused. Continue when you’ve added the extension.';
			pairing = undefined;
			waitingForExtension = false;
		}, 600_000);
		return () => {
			controller.abort();
			clearTimeout(timer);
			if (fallback) clearTimeout(fallback);
			clearTimeout(expiry);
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

	async function saveOrganization(input: HTMLInputElement) {
		savingOrganization = true;
		try {
			const response = await fetch('/api/cloud/organization', {
				method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(input.value)
			});
			if (!response.ok) throw new Error(await response.text());
			cloud = await response.json();
			organizationRefusal = null;
		} catch (error) {
			organizationRefusal = (error as Error).message;
		} finally {
			savingOrganization = false;
		}
	}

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
			if (installed.length) await checkToolkit();
			if (running?.bundled || !running?.released) {
				if (!setupError()) checkResult = 'Checked installed Agents.';
				return;
			}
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

	async function updateEverything() {
		if (includeHost) sent = release;
		const queued = await setUp({ action: 'update', agents: startable.map((entry) => entry.agent), stampede: includeHost });
		if (!queued) sent = undefined;
	}

	function apply() {
		if (!release) return;
		confirming = false;
		sent = release;
		device?.send({ type: 'update.apply', version: release.version, endsTerminals: release.endsTerminals, interrupts: release.interrupts.map((chat) => chat.chatId) });
	}

	async function changeIcon(change: Parameters<typeof saveIconSetting>[0]) {
		savingIcon = true;
		iconRefusal = '';
		try {
			await saveIconSetting(change);
		} catch (error) {
			iconRefusal = (error as Error).message;
		} finally {
			savingIcon = false;
		}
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

{#snippet notes(entries: { version: string; notes: string[] }[], target: string)}
	<div class="entries" role="region" aria-label="What's new" tabindex="-1">
		{#each entries as entry (entry.version)}
			<section aria-labelledby="{target}-entry-{entry.version}">
				<span class="version" id="{target}-entry-{entry.version}">{entry.version}</span>
				<ul>{#each entry.notes as note, index (index)}<li>{note}</li>{/each}</ul>
			</section>
		{/each}
	</div>
{/snippet}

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
					{#if installed.length || setupError()}
						<section class="group update" aria-label="Agent updates">
							{#each installed as entry (entry.agent)}
								{@const info = entry.work!}
								<div class="row">
									<div class="text">
										<span class="label">{entry.name} {info.version ?? ''}</span>
										{#if info.error}
											<p role="alert">{info.error}</p>
										{:else if info.update}
											<p>Version {info.update} available</p>
										{:else}
											<p>{info.unchecked ? 'Couldn’t check for updates' : updateCheck() || checkResult ? 'Up to date' : 'Automatic checks off'}</p>
										{/if}
									</div>
									{#if info.phase}
										<Loading label={phaseLabels[info.phase]} still={!underway(info.phase)} />
									{:else if info.update}
										<Button disabled={replacing} onclick={() => setUp({ action: 'update', agents: [entry.agent] })}>{info.error ? 'Retry' : 'Update'}</Button>
									{/if}
									<ProgressLine active={underway(info.phase)} />
								</div>
							{/each}
							{#if updates.length}
								<div class="row">
									<div class="text">
										{#if replacing}<p>Stampede is updating. Agents can update once it restarts.</p>
										{:else if includeHost && startable.length}<p>Includes Stampede {includeHost}. Stampede restarts last.</p>
										{:else if warned && applicable}<p>Update Stampede separately to review affected Chats and Terminals.</p>
										{:else}<p>Open Chats keep the version they started with.</p>{/if}
									</div>
									<Button variant="primary" busy={!startable.length && installed.some((entry) => underway(entry.work?.phase))} disabled={!startable.length || replacing} onclick={updateEverything}>
										{startable.length ? `Update everything (${startable.length + Number(!!includeHost)})` : 'Updating…'}
									</Button>
								</div>
							{/if}
							{#if setupError()}<div class="row"><p role="alert">{setupError()}</p></div>{/if}
						</section>
					{/if}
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
									{#if applicable && warned && agentsBusy}<p>You can update Stampede once Agent updates finish.</p>{/if}
								</div>
								<div class="control">
									{#if applicable}
										<Button variant="primary" busy={sent === update} disabled={sent === update || warned && agentsBusy} onclick={() => (warned ? (confirming = true) : apply())}>Update</Button>
									{:else}
										<Loading label={progress[release.state] ?? ''} percent={release.percent} still={!underway(release.state)} />
									{/if}
								</div>
								<ProgressLine active={replacing} percent={release.percent} />
							</div>
							{@render notes(release.entries, 'host')}
						</section>
					{/if}
					<div class="group">
						{#if running}
							<div class="row">
								<div class="text">
									<span class="label">{work ? 'Stampede Work' : 'Stampede'} {running.version}{running.released ? '' : ' (source build)'}</span>
									{#if hostInfo().msix}<p>The Microsoft Store updates Stampede Work.</p>{/if}
									{#if checkResult && !release}<p role="status">{checkResult}</p>{/if}
									{#if checkError}<p role="alert">{checkError}</p>{/if}
								</div>
								{#if running.released || installed.length || work}
									<div class="control"><Button busy={checkingNow} disabled={busy} onclick={checkNow}>Check now</Button></div>
								{/if}
							</div>
						{/if}
						{#if hostInfo().msix}
							<section class="row" aria-labelledby="report-content-label">
								<div class="text">
									<span class="label" id="report-content-label">AI-generated content</span>
									<p>Report a harmful response to your AI provider or the Stampede developer.</p>
								</div>
								<div class="control">
									<Button onclick={() => (reporting = true)}>Report content</Button>
								</div>
							</section>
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
						{#if settingsState.push !== 'unsupported'}
							<section class="row" aria-labelledby="notifications-label">
								<div class="text">
									<span class="label" id="notifications-label">Notifications</span>{@render scope(false)}
									<p id="notifications-help">Notifies this browser when a Tab needs attention and this browser isn't showing it.</p>
								</div>
								<div class="control">
									<Button disabled={pushPending || settingsState.push === 'blocked'} onclick={notify} aria-describedby="notifications-help">{pushLabel}</Button>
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
						{#if running?.released || installed.length || work}
							<section class="row" aria-labelledby="update-check-label">
								<div class="text">
									<span class="label" id="update-check-label">Check for Updates</span>{@render scope(true)}
									<p id="update-check-help">Looks for {!installed.length && !work ? 'a newer Release' : (running?.bundled || !running?.released) ? 'Agent updates' : 'Stampede and Agent updates'} every half hour while a device is connected. Never updates without your click.</p>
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
					<h4 id="icons-label">Project icons</h4>
					<div class="group" role="group" aria-labelledby="icons-label">
						<section class="row">
							<div class="text">
								<span class="label" id="auto-icons">Generate icons for new Projects</span>
								<p id="auto-icons-help">Send the folder name and icon instructions to the selected Rig. This uses your provider allowance. Existing icons and chosen initials stay in place.</p>
							</div>
							<div class="control">
								<Toggle aria-labelledby="auto-icons" aria-describedby="auto-icons-help" disabled={savingIcon || (!rigs().length && !iconSettings().automatic)} bind:checked={() => iconSettings().automatic, (automatic) => changeIcon({ automatic })} />
							</div>
						</section>
						<section class="row">
							<div class="text">
								<label for="icon-rig">Project icon Rig</label>
								<p>Choose “Change project icon” in the Project rail to preview a new icon.</p>
							</div>
							<div class="control">
								<Select id="icon-rig" value={iconSettings().rig ?? ''} disabled={savingIcon || !rigs().length} onchange={(event) => changeIcon({ rig: event.currentTarget.value || null })}>
									<option value="">{commitRig() ? 'Commit Rig · ' + commitRig() : 'No Rigs'}</option>
									{#each rigs() as rig (rig.name)}
										<option value={rig.name}>{rig.name}</option>
									{/each}
								</Select>
							</div>
							<div class="field">
								<label for="icon-instructions">Icon instructions</label>
								<TextArea id="icon-instructions" rows={4} value={iconSettings().instructions} onchange={async (event) => {
									const field = event.currentTarget;
									await changeIcon({ instructions: field.value });
									if (!iconRefusal) field.value = iconSettings().instructions;
								}} aria-describedby="icon-help" />
								<p id="icon-help">Describe the style you want. Clear to restore the default.</p>
								{#if iconRefusal}<p role="alert">{iconRefusal}</p>{/if}
							</div>
						</section>
					</div>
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
						{#each (['chats', 'others'] as const) as group}
							<section class="row" aria-labelledby="{group}-tabs-label">
								<div class="text">
									<span class="label" id="{group}-tabs-label">{group === 'chats' ? 'Chat tabs' : 'Other tabs'}</span>{@render scope(false)}
									{#if group === 'chats'}<p>Both shows Tabs {phone ? 'at the bottom' : 'on top'} and in the Project rail.</p>{/if}
								</div>
								<div class="control">
									<Segmented aria-labelledby="{group}-tabs-label" options={placements} bind:value={() => tabPlacement[group], (value) => selectPlacement(group, value)} />
								</div>
							</section>
						{/each}
						<section class="row" aria-labelledby="sidebar-side-label">
							<div class="text">
								<label id="sidebar-side-label" for="sidebar-side">Sidebar position</label>{@render scope(false)}
								<p id="sidebar-side-help">Applies to the desktop layout. On phones, the Sidebar opens from the right.</p>
							</div>
							<div class="control">
								<Select id="sidebar-side" value={sidebarPosition.side} onchange={(event) => selectSidebarSide(event.currentTarget.value as SidebarSide)} aria-describedby="sidebar-side-help">
									<option value="left">Left</option>
									<option value="right">Right</option>
								</Select>
							</div>
						</section>
						{#if finePointer.current}
							<section class="row" aria-labelledby="compact-label">
								<div class="text">
									<span class="label" id="compact-label">Compact lists</span>{@render scope(false)}
									<p id="compact-help">Reduce row spacing in Files, search results, Git and Compare.</p>
								</div>
								<div class="control">
									<Toggle aria-labelledby="compact-label" aria-describedby="compact-help" bind:checked={() => listDensity.compact, selectCompactLists} />
								</div>
							</section>
						{/if}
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
						{#if work}
							<WorkAgents settings />
						{:else if toolkit()}
							<AgentSetup agents={toolkit()!} onsetup={projectId && device ? (agent, step) => { device.send({ type: `setup.${step}`, agent, projectId }); open = false; } : undefined} />
						{/if}
						{#if !work && !projectId}<p>Open a Project to install or sign in to an Agent.</p>{/if}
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
					<p class="lede">Agents share a separate browser profile on this Host, so your everyday tabs and sign-ins stay private. You can also add a browser on another computer.</p>
					<div class="group">
						<section class="row browser-step" aria-label="Host browser">
							<div class="text" aria-live="polite">
								<div class="step-head">
									<span class="label">Host</span>
									{#if browser?.browserName}<Badge tone="soft">{browser.browserName}</Badge>{/if}
									{#if browser?.paired}<span class="cloud-status"><span class="ready-dot"></span>Ready</span>{/if}
								</div>
								{#if !browser}
									<p>{browserError ? 'Could not check the Stampede browser.' : 'Checking browser…'}</p>
								{:else if !browser.browserName}
									<p>Install Google Chrome or Microsoft Edge on this Host, then check again.</p>
								{:else if browser.paired}
									<p>Open the Stampede browser to sign in to the websites you want Agents to use.</p>
								{:else if browserBusy === 'setup'}
									<p>Installing OpenCode Browse on this Host…</p>
								{:else if waitingForExtension || browserBusy === 'extension'}
									<p>Add OpenCode Browse from the Chrome Web Store in the window Stampede opens on this Host. Stampede will pair it automatically.</p>
								{:else if pairing || browserBusy === 'pair'}
									<p>{showCode && pairing ? 'Use this one-time code if the extension hasn’t connected.' : 'Connecting the Browse extension…'}</p>
								{:else if !browser.browseInstalled}
									<p>Stampede will install OpenCode Browse on this Host and open {browser.browserName}. {browser.extensionAdded ? 'It will connect the existing extension.' : 'Approve the extension there to finish setup.'}</p>
								{:else if browser.extensionAdded}
									<p>OpenCode Browse is installed. Connect the extension to let Agents use this browser.</p>
								{:else}
									<p>OpenCode Browse is installed. Approve its extension in the window Stampede opens to finish setup.</p>
								{/if}
								{#if browserRefusal}<p role="alert">{browserRefusal}</p>{/if}
							</div>
							<div class="control">
								{#if !browser?.browserName}
									<Button disabled={!browser && !browserError} onclick={() => loadBrowser()}>Check again</Button>
								{:else if browser.paired}
									<Button busy={browserBusy === 'open'} disabled={!!browserBusy} onclick={() => browserAction('open')}>Open Stampede browser</Button>
								{:else if waitingForExtension}
									<Button onclick={() => browserAction('extension')}>Reopen store</Button>
								{:else if pairing}
									{#if showCode}
										<Button onclick={() => browserAction('pair')}>Retry pairing</Button>
									{:else}
										<Button onclick={() => (showCode = true)}>Show pairing code</Button>
									{/if}
								{:else}
									<Button variant="primary" disabled={!!browserBusy} busy={!!browserBusy} onclick={() => browserAction('setup')}>
										{setupLabel}
									</Button>
								{/if}
							</div>
							{#if pairing && showCode}
								<div class="field pairing">
									<div class="pairing-code">
										<code>{pairing.code}</code>
										<Button size="sm" onclick={copyPairingCode}><Copy />{copiedCode ? 'Copied' : 'Copy'}</Button>
									</div>
									<p>{pairing.instruction}</p>
								</div>
							{:else if waitingForExtension}
								<Button variant="link" onclick={() => browserAction('pair')}>Pair with a code</Button>
							{:else if browserRefusal && !browser?.browseInstalled}
								<Button variant="link" onclick={() => browserAction('install')}>Run installer in Terminal</Button>
							{/if}
						</section>
						{#each browser?.remotes ?? [] as remote (remote.name)}
							<section class="row" aria-label={remote.name}>
								<div class="text">
									<div class="step-head">
										<span class="label">{remote.name}</span>
										{#if remote.paired}<span class="cloud-status"><span class="ready-dot"></span>Ready</span>{/if}
									</div>
									<p>{remote.paired ? 'A browser on another computer, with the sign-ins of the profile it was added from.' : 'No longer paired with OpenCode Browse. Remove it, then add it again.'}</p>
								</div>
								<div class="control">
									<Button onclick={() => removeRemote(remote.name)}>Remove</Button>
								</div>
							</section>
						{/each}
						{#if remoteRefusal}<div class="row"><p role="alert">{remoteRefusal}</p></div>{/if}
						{#if browser && thisBrowser.addable && !hostInfo().local}
							<section class="row browser-step" aria-label="Browser on this computer">
								<div class="text" aria-live="polite">
									<span class="label">Browser on this computer</span>
									{#if remotePairing}
										<p>Waiting for {remotePairing.name}. The code works once, within 10 minutes.</p>
									{:else}
										<p>Agents use the profile you add it from, with its tabs and sign-ins. Website access still applies.</p>
									{/if}
								</div>
								<div class="control">
									{#if remotePairing}
										<Button disabled={remoteBusy} busy={remoteBusy} onclick={() => remotePairing && cancelRemote(remotePairing.id)}>Cancel</Button>
									{:else}
										<Button variant="primary" disabled={remoteBusy || !remoteName.trim()} busy={remoteBusy} onclick={addRemote}>Add browser</Button>
									{/if}
								</div>
								{#if remotePairing}
									<div class="field pairing">
										<ol class="pairing-steps">
											<li>Add OpenCode Browse to this browser. <Button variant="link" onclick={() => window.open(browser?.storeUrl, '_blank', 'noopener')}>Open Chrome Web Store</Button></li>
											<li>On its setup page, or its Options if it was already added, choose Connect an agent on another computer and enter:</li>
										</ol>
										<div class="pairing-values">
											<span class="label">Relay address</span>
											<code>{remotePairing.address}</code>
											<Button size="sm" onclick={() => copyRemote('address')}><Copy />{copiedRemote === 'address' ? 'Copied' : 'Copy'}</Button>
											<span class="label">Pairing code</span>
											<code>{remotePairing.code}</code>
											<Button size="sm" onclick={() => copyRemote('code')}><Copy />{copiedRemote === 'code' ? 'Copied' : 'Copy'}</Button>
										</div>
									</div>
								{:else}
									<div class="field">
										<label for="remote-browser-name">Name</label>
										<TextField id="remote-browser-name" bind:value={remoteName} maxlength={40} aria-describedby="remote-browser-name-help" />
										<p id="remote-browser-name-help">Agents use it when you ask for this browser in a Chat.</p>
									</div>
								{/if}
							</section>
						{:else if browser && !hostInfo().local}
							<p class="row">To add this computer's browser, open Stampede in Chrome or Edge on a computer.</p>
						{/if}
						{#if browserNames.length > 1}
							<section class="row" aria-labelledby="default-browser-label">
								<div class="text">
									<span class="label" id="default-browser-label">Default browser</span>
									<p>Agents open tabs here unless you name another browser in the Chat.</p>
								</div>
								<div class="control">
									<Select aria-labelledby="default-browser-label" value={browser?.defaultBrowser ?? ''} onchange={(event) => chooseDefaultBrowser(event.currentTarget.value)}>
										{#each browserNames as name (name)}<option value={name}>{name}</option>{/each}
									</Select>
								</div>
							</section>
						{/if}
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
								<label id="fly-label" for="fly-organization">Fly.io organization</label>
								{#if savingOrganization || (!cloud && !cloudError)}
									<p>Checking Fly.io…</p>
								{:else if cloud?.access === 'ready'}
									<p>Sprites are created here, over SSH.</p>
								{:else if cloud?.access === 'refused'}
									<p>{cloud.reason}</p>
									<p>If this Host's SSH key isn't approved yet, run <code>ssh {cloud.organization}@sprites.dev</code> in a Terminal and follow its link.</p>
								{:else if cloudError}
									<p>Could not check Fly.io.</p>
								{:else}
									<p>The slug of an organization that uses Sprites 2, such as <code>my-org</code>.</p>
								{/if}
								{#if organizationRefusal}<p role="alert">{organizationRefusal}</p>{/if}
							</div>
							{#if cloud?.access === 'ready' && !savingOrganization}<span class="cloud-status"><span class="ready-dot"></span>Ready</span>{/if}
							{#if cloud}
								<div class="control"><TextField id="fly-organization" value={cloud.organization ?? ''} placeholder="my-org" autocomplete="off" autocapitalize="off" spellcheck={false} disabled={savingOrganization} onchange={(event) => saveOrganization(event.currentTarget)} /></div>
							{/if}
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
					{#if cloud?.access === 'ready'}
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
{#if hostInfo().msix}
	<Dialog bind:open={reporting} title="Report content" description="These forms open in your browser. Stampede doesn’t attach your Chat or files.">
		<div class="group">
			<div class="row">
				<div class="text">
					<span class="label">AI response</span>
					<p>For {agentNames.codex}, <a href="https://openai.com/form/report-content/" target="_blank" rel="noopener noreferrer">report to OpenAI</a>.</p>
					<p>For {agentNames['claude-code']}, <a href="https://claude.com/form/anthropic-content-reporting" target="_blank" rel="noopener noreferrer">report to Anthropic</a>.</p>
					<p>For other Agents, contact your AI provider.</p>
				</div>
			</div>
			<div class="row">
				<div class="text">
					<span class="label">Stampede</span>
					<p>To report harmful content or how Stampede handled it, <a href="https://davidaflood.com/contact" target="_blank" rel="noopener noreferrer">contact the Stampede developer</a>. Name the Agent and leave out private details.</p>
				</div>
			</div>
		</div>
		{#snippet actions()}
			<Button onclick={() => (reporting = false)}>Done</Button>
		{/snippet}
	</Dialog>
{/if}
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
		<Button variant="primary" tone="danger" disabled={!!destroying} onclick={() => foreign && destroyHost(foreign, true)}>Destroy</Button>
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
		overflow: clip;
	}

	.update .row {
		position: relative;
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

	.text a {
		color: var(--accent);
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

	.pairing-steps {
		margin: 0;
		padding-left: var(--space-6);
		color: var(--muted-fg);
		font-size: var(--font-size-sm);
		line-height: 1.5;
	}

	.pairing-values {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		align-items: center;
		gap: var(--space-2) var(--space-3);
	}

	.pairing-values .label {
		font-size: var(--font-size-sm);
	}

	.pairing-values code {
		overflow-wrap: anywhere;
	}

	.pairing-code code,
	.pairing-values code {
		font-size: var(--font-size-lg);
		font-weight: 600;
		letter-spacing: 0.08em;
		user-select: all;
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
