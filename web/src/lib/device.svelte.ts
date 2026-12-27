import type { Assistant, Disabled, ProjectLinks } from '#lib/assistants.svelte.ts';
import type { Attention } from '#lib/attention.ts';
import type { Listed } from '#lib/automations.svelte.ts';
import type { CopyTask } from '#lib/chat/copies.ts';
import type { Owner } from '#lib/owner.ts';
import { rememberHost } from '#lib/host-info.svelte.ts';
import type { HostInfo } from '#lib/paths.ts';
import { loadConfig, type Agent } from '#lib/config.svelte.ts';
import type { State } from '#lib/editor/lsp.svelte.ts';
import type { Trunk, Update } from '#lib/git.ts';
import type { Meaning } from '#lib/memory.svelte.ts';
import type { PrReview } from '#lib/pr-reviews.ts';
import type { ToolkitAgent } from '#lib/toolkit.svelte.ts';
import { on } from 'svelte/events';

export { tabOf, type Attention } from '#lib/attention.ts';
export { DRAWER, ownerKey, type Owner } from '#lib/owner.ts';

export type Project = { id: string; path: string; icon?: string; worktree?: Worktree };

type Recorded<T> = { state: 'missing' } | { state: 'unreadable'; error: string } | { state: 'found'; value: T };

/** What this Host recorded about one former Cloud Host; none of it says what the Sprite holds now. */
export type FormerHost = { sprite: string | null; address: string | null; parent: string | null; project: string | null; branch: string | null; path: string | null; tip: string | null; inSync: boolean | null };

export type CloudRecovery = { acknowledged: boolean; organization: Recorded<string>; hosts: Recorded<FormerHost[]>; records: string; config: string; recoveryFile: string; recoveryError?: string };

export type Worktree = { parent: string } & ({ epic: string; role: 'integration' | { ticket: number } | { reviewer: number } } | { branch: string } | { commit: string });

export type Status = 'working' | 'waiting' | 'done';

export type Terminal = {
	id: string;
	owner: Owner;
	label: string;
	state: 'live' | 'closing' | 'ended';
	running?: string[];
	pending?: string;
};

export type ToolCall = { kind: 'read' | 'search' | 'fetch' | 'web' | 'mcp' | 'approval' | 'swarm' | 'other'; name: string; detail: string; rationale?: string; status?: 'running' | 'ok' | 'failed' };

export type Subagent = {
	kind: 'subagent';
	id: string;
	conversation?: string;
	origin?: 'harness' | 'stampede';
	name?: string;
	role?: string;
	agent?: Agent;
	task: string;
	status: Status;
	outcome?: 'completed' | 'failed' | 'stopped';
	prompt?: string;
	report?: string;
	model?: string;
	effort?: string;
	startedAt?: number;
	totals?: { durationMs: number; tools: number; tokens?: number };
	activity?: string | null;
	workflow?: { phases: string[]; queued?: { label: string; phase?: string }[]; attempts?: Record<string, number> };
	items: Item[];
	elided?: true;
};

export type Item =
	| { kind: 'user'; text: string; images: number; imageUrls?: string[]; template?: string; rewindFrom?: number; at?: number }
	| { kind: 'text'; text: string; streaming: boolean; phase: 'commentary' | 'final'; at?: number }
	| { kind: 'thinking'; seconds: number; text?: string; elided?: true }
	| { kind: 'tools'; calls: ToolCall[] }
	| { kind: 'html'; title: string; html: string; elided?: true }
	| { kind: 'media'; title: string; asset: string }
	| { kind: 'automation'; id: string; message: string }
	| { kind: 'draft'; id: string; title: string }
	| { kind: 'linked'; id: string; title: string }
	| { kind: 'integration'; id: string; name: string }
	| { kind: 'copy'; id: string; task: CopyTask }
	/** `revision` is of the save it offers to undo. */
	| { kind: 'memory'; id: string; revision?: number }
	| { kind: 'identity'; id: string }
	| Subagent
	| { kind: 'edit'; path: string; diff: string; added: number; removed: number; write?: true; elided?: true }
	| { kind: 'canvas'; canvas: string; added: number; removed: number; write?: true; missing?: true }
	| { kind: 'command'; command: string; status: 'running' | 'ok' | 'failed'; output: string; startedAt?: number; elided?: true; powershell?: true }
	| { kind: 'shell'; command: string; status: 'running' | 'ok' | 'failed'; output: string; startedAt?: number; pending?: true; elided?: true }
	| { kind: 'notice'; notice: 'compacted' | 'error' | 'limit' | 'interrupted' | 'rewound' | 'delegation' | 'tickets' | 'speed' | 'unprotected'; text: string }
	/** Stands in for an item until its page arrives. */
	| { kind: 'unloaded' };

export type Request = (
	| { kind: 'command'; id: string; words: string[][]; suggestion: string[][]; sessionPrefixes: boolean; allowRules?: boolean; powershell?: true }
	| { kind: 'question'; id: string; questions: Question[] }
	| { kind: 'plan'; id: string; plan: string }
	| { kind: 'edit'; id: string; path: string; diff: string }
	| { kind: 'other'; id: string; title: string; detail: string }
	| { kind: 'website'; id: string; website: string; level: WebsiteLevel; drawer?: true }
) & { subagent?: string };

export type WebsiteLevel = 'read' | 'act';

export type QuestionImage = { title: string; asset: string };
export type Question = { id: string; header: string; question: string; type?: 'single' | 'multiple' | 'text'; image?: QuestionImage; options: { id?: string; label: string; description: string; preview?: string; image?: QuestionImage; recommended?: boolean }[]; multiSelect: boolean };
export type QuestionResponse = { selected: string[]; text: string; skipped: boolean };
export type AnsweredQuestions = { source?: string; after: number; questions: Question[]; answers: string[][]; responses?: Record<string, QuestionResponse>; cancelled?: boolean; instruction?: string; images?: QuestionImage[] };
export type Image = { mediaType: string; data: string };
export type Answer = { allow: true; rule?: { prefix: string[]; scope: 'chat' | 'always' }[]; grant?: WebsiteLevel } | { allow: false; instead?: string; responses?: Record<string, QuestionResponse>; images?: Image[] } | { answers: string[][] } | { responses: Record<string, QuestionResponse>; images?: Image[] };
export type Todo = { text: string; status: 'pending' | 'active' | 'done' };

export type Cache = { expires: number; then: 'probably-warm' | 'probably-cold' | 'cold'; settles?: number };

export type Context = { used: number; window: number; cache?: Cache };

export type Tokens = { input: number; output: number };

export type Setting = 'model' | 'effort' | 'speed' | 'ultracode' | 'mode';

export type SettingChange = { after: number; setting: Setting; from: string | null; to: string | null; pending?: boolean };
export type Settings = Partial<Record<Setting, string>> & { pending?: Setting[] };

export type Choice = { value: string; label: string; detail?: string };

export function chosen(setting: Setting, settings: Settings, choices: Record<Setting, Choice[]>) {
	return settings[setting] ?? (setting === 'speed' || setting === 'ultracode' ? choices[setting][0]?.value : undefined);
}

export type Capabilities = {
	ready: boolean;
	forks: boolean;
	rewinds: boolean;
	compacts: boolean;
	/** Older Hosts send raw model ids. */
	models: (Choice | string)[];
	efforts: string[];
	speeds: Choice[];
	ultracode: boolean;
	modes: Choice[];
	commands: { name: string; description: string; hint: string }[];
	sideQuestions: boolean;
};

export type SideQuestion = { question: string; state: 'asking' | 'answered' | 'failed' | 'cancelled'; answer?: string; notice?: string; error?: string; copy: boolean };
export type SideProgress = 'started' | 'retrying';

export type Builtin = Setting | 'compact' | 'rewind';

/** A message sent to the Agent that its transcript doesn't show yet. */
export type Unread = { text: string; images: number };

export type Running = { kind: 'command' | 'subagent'; label: string };

export type Chat = {
	cwd?: string;
	moved?: boolean;
	snapshotGap?: number;
	locationError?: string;
	recovery?: { path: string; token: string; fork: boolean }[];
	id: string;
	owner: Owner;
	rig: string;
	agent: Agent;
	status: Status;
	/** Nanoseconds since the epoch. */
	created: number;
	statusSince?: number;
	closing?: true;
	agentSession?: string;
	/** The version its running Agent reports. */
	agentVersion?: string;
	sessionStore?: string;
	title?: string;
	activity?: string | null;
	background?: boolean;
	running?: Running[];
	/** The Chat's Compute jobs: those still live, then its latest finished. */
	compute?: ComputeJob[];
	context: Context | null;
	tokens: Tokens | null;
	queued: string[];
	queueRevision: number;
	unread?: Unread[];
	todos: Todo[];
	answeredQuestions: AnsweredQuestions[];
	settings: Settings;
	settingChanges?: SettingChange[];
	handoffFrom?: string;
	forkedFrom?: string;
	/** Its Agent hasn't started; the transcript is its Session's snapshot. */
	dormant?: true;
	/** The Rigs a Dormant Chat can resume with: its Agent's, sharing its history store. */
	rigs?: string[];
	/** Why its Session can never resume. */
	ended?: Ended;
	/** The Session's directory no longer exists, so it continues only in a new Chat. */
	gone?: true;
	/** The title of the Session whose messages this Chat received as context. */
	continuedFrom?: string;
	landing?: { item?: number; query?: string };
	draft?: string;
	draftImages?: string[];
};

export type ComputePhase = 'queued' | 'preparing' | 'running' | 'collecting' | 'completed' | 'failed' | 'cancelled' | 'interrupted' | 'uncertain';
/** Times are milliseconds since the epoch on the Host. */
export type ComputeJob = { id: string; command: string; destination: string; phase: ComputePhase; reason?: string; submittedAt: number; startedAt?: number; endedAt?: number; exitCode?: number };

export type ChatSummary = Pick<Chat, 'id' | 'created' | 'owner' | 'rig' | 'agent' | 'title' | 'status' | 'statusSince' | 'activity' | 'background' | 'dormant' | 'closing' | 'locationError'>;

export type Reading = { agent: Agent; window: 'five-hour' | 'weekly' | 'monthly' | 'session'; group?: { name: string; short: string }; used?: number; consumption?: { amount: number; unit: 'credits' | 'requests' | 'tokens' }; chatId?: string; sessionId?: string; partial?: boolean; startsAt?: number; resetsAt?: number; readAt: number };

export type ResetCredits = { availableCount: number; expiresAt?: number; creditId?: string };

export type SessionKey = { agent: Agent; store: string; sessionId: string };
export type Coverage = { indexed: number; total: number; stale: Agent[]; ended: number; bytes: { index: number; archive: number } };
export type Ended = 'aged' | 'cloud' | 'missing';
/** `project` is absent for a Session that ran in the Drawer. */
export type Session = { key: SessionKey; project?: { id: string; path: string }; title: string; updatedAt: number; ended?: Ended; chatId?: string };
export type FoundSession = Session & { item?: number; matches: number; excerpt?: { who: 'user' | 'agent'; text: string; ranges: [number, number][] } };

export type TicketStatus = 'not-started' | 'in-progress' | 'merging' | 'merged' | 'skipped';
export type TicketTag = 'routine' | 'judgment' | 'frontend-design';

export type Note = { author: 'agent' | 'user' | 'stampede'; text: string; at: number };

export type Claim = { chat: string; rig: string; edited?: boolean };

export type Ticket = {
	number: number;
	title: string;
	body: string;
	blockers: number[];
	tags?: TicketTag[];
	rig?: string;
	status: TicketStatus;
	notes: Note[];
	claim?: Claim;
	worktree?: string;
	attention?: string;
	resolver?: string;
	releasing?: boolean;
};

export type Run = { rig: string; parallel: number; reviewers?: string[]; remediator?: string; paused?: { reason: 'user' } | { reason: 'storage'; message: string } | { reason: 'usage'; agent: Agent; window: Reading['window']; resetsAt?: number } };

export type Epic = {
	slug: string;
	title: string;
	brief: string;
	setup: string | null;
	archived: boolean;
	base?: string;
	integration?: string;
	run?: Run;
	landed?: { base: string; head: string };
	kept?: string;
	notes?: Note[];
	tickets: Ticket[];
	review?: Review;
	findings?: Finding[];
};

export type Reviewer = { number: number; rig: string; chat?: string; worktree?: string; reported?: boolean; failed?: string };

export type Review = {
	reviewers: Reviewer[];
	remediator?: { rig: string; chat?: string; commit?: string; failed?: string };
	ended?: boolean;
};

export type Finding = {
	number: number;
	rig: string;
	title: string;
	body: string;
	at: number;
	judgment?: { accepted: boolean; reason: string; at: number };
};

export type Found = { line?: number; column?: number; preview: string };

export type Search = {
	searchId: string;
	projectId: string;
	query: string;
	regex: boolean;
	caseSensitive: boolean;
	wholeWord: boolean;
	include: string[];
	exclude: string[];
	includeIgnored: boolean;
};

export type ServerMessage =
	| { type: 'hello'; host: HostInfo; version: string; buildId: string; released: boolean; bundled?: boolean; projects?: Project[]; terminals: Terminal[]; chats: Chat[]; assistants?: Assistant[]; projectLinks?: ProjectLinks[]; disabledAssistants?: Disabled[]; automations?: Listed; cloudRecovery?: CloudRecovery | null; terminalNotice?: boolean }
	| { type: 'terminal.created'; terminal: Terminal }
	| { type: 'terminal.create.error'; projectId?: string; error: string }
	| { type: 'toolkit.changed'; agents: ToolkitAgent[] }
	| { type: 'terminals.changed'; projectId?: string; drawer?: true; terminals: Terminal[] }
	| { type: 'terminal.title'; terminalId: string; label: string }
	| { type: 'terminal.attached'; terminalId: string; channel: number; cols: number; rows: number }
	| { type: 'terminal.resized'; terminalId: string; cols: number; rows: number }
	| { type: 'chat.created'; chat: Chat; opened?: boolean }
	| { type: 'chat.handoff.error'; chatId: string; error: string }
	| { type: 'chat.handoff.drafted'; chatId: string; text: string }
	| { type: 'chat.open.error'; projectId?: string; error: string }
	| { type: 'chat.fork.error'; chatId: string; error: string }
	| { type: 'chat.restart.error'; chatId: string; error: string }
	| { type: 'chat.continue.error'; chatId: string; error: string }
	| { type: 'chat.relocated'; from: string; chat: Chat }
	| { type: 'chat.moved'; chatId: string; chat: Chat }
	| { type: 'chat.move.error'; chatId: string; error: string }
	| { type: 'chats.changed'; projectId?: string; assistantId?: string; drawer?: true; chats: Chat[] }
	| { type: 'assistants.changed'; assistants: Assistant[]; projectLinks?: ProjectLinks[]; disabled?: Disabled[] }
	| { type: 'automations.changed'; listed: Listed }
	| { type: 'assistant.error'; assistantId?: string | null; error: string }
	| { type: 'thread.created'; assistantId: string; threadId: string }
	| { type: 'thread.renewed'; threadId: string }
	| { type: 'thread.renew.error'; threadId: string; error: string }
	/** A page of a Session the Thread held, ending at the `before` it answers. */
	| { type: 'thread.earlier'; threadId: string; key: SessionKey; before: number | null; start: number; items: Item[]; answered: AnsweredQuestions[] }
	| { type: 'thread.earlier.error'; threadId: string; key: SessionKey; error: string }
	/** A transcript's latest page. `outline` has the items before `start` that show outside the transcript, by index. */
	| { type: 'chat.items'; chatId: string; items: Item[]; start?: number; outline?: [number, Item][] }
	| { type: 'chat.earlier'; chatId: string; start: number; items: Item[] }
	| { type: 'chat.item'; chatId: string; index: number; item: Item }
	| { type: 'chat.append'; chatId: string; index: number; text: string }
	| { type: 'chat.status'; chatId: string; status: Status; since?: number }
	| { type: 'chat.background'; chatId: string; background: boolean; running?: Running[] }
	| { type: 'chat.activity'; chatId: string; activity: string | null }
	| { type: 'chat.compute'; chatId: string; jobs: ComputeJob[] }
	| { type: 'chat.meters'; chatId: string; context: Context | null; tokens: Tokens | null }
	| { type: 'sessions.listed'; projectId: string; requestId?: string | null; next?: string | null; sessions: Session[]; coverage: Coverage }
	| { type: 'sessions.found'; searchId: string; results: FoundSession[]; coverage: Coverage }
	| { type: 'sessions.preview'; previewId: string; key: SessionKey; items: Item[]; focus: number }
	| { type: 'chat.todos'; chatId: string; todos: Todo[] }
	| { type: 'chat.queued'; chatId: string; queued: string[]; revision: number }
	| { type: 'chat.unread'; chatId: string; unread: Unread[] }
	/** This Device's own, as it sends a message, so the message shows before the Host answers. */
	| { type: 'chat.sent'; chatId: string; text: string; queue: boolean; images: number }
	| { type: 'chat.sideQuestions'; chatId: string; thread: SideQuestion[]; progress?: SideProgress }
	| { type: 'chat.unqueued'; chatId: string; text: string; images: Image[] }
	| { type: 'chat.request'; chatId: string; request: Request }
	| { type: 'chat.resolved'; chatId: string; requestId: string }
	| { type: 'chat.settings'; chatId: string; settings: Settings; settingChanges?: SettingChange[] }
	| { type: 'chat.capabilities'; chatId: string; capabilities: Capabilities }
	| { type: 'config.changed' }
	| { type: 'host.changed'; host: HostInfo }
	| { type: 'pong' }
	| { type: 'projects.changed'; projects: Project[] }
	| { type: 'cloud.recovery'; recovery: CloudRecovery | null }
	| { type: 'terminal.notice'; due: boolean }
	| { type: 'project.opened'; projectId: string; generateIcon?: boolean }
	| { type: 'project.error'; path: string; error: string }
	| { type: 'picker.listed'; requestId: string; directories: string[]; locations: string[]; documents: string | null; desktop: string | null; error: string | null }
	| { type: 'fs.changed'; projectId: string; paths: string[]; git?: true; overflow?: true }
	| { type: 'snapshots.changed'; projectId: string }
	| { type: 'attention.changed'; items: Attention[] }
	| { type: 'meaning.changed'; meaning: Meaning }
	| { type: 'usage.changed'; readings: Reading[]; codexResets?: ResetCredits | null }
	| { type: 'git.changed'; projectId: string }
	| { type: 'origin.changed'; trunks: Record<string, Trunk>; update?: Update }
	| { type: 'epics.changed'; projectId: string; epics: Epic[] }
	| { type: 'pr-reviews.changed'; projectId: string; reviews: PrReview[] }
	| { type: 'epic.changed'; projectId: string; epic: Epic }
	| { type: 'ticket.started'; projectId: string; epic: string; ticket: number; chatId: string }
	| { type: 'ticket.error'; projectId: string; epic: string; ticket: number; error: string }
	| { type: 'search.started'; searchId: string }
	| { type: 'search.results'; searchId: string; file: string; matches: Found[] }
	| { type: 'search.done'; searchId: string; truncated: boolean; error?: string }
	| { type: 'lsp.switch'; projectId: string; on: boolean }
	| { type: 'lsp.state'; channel: string; state: State }
	| { type: 'lsp'; channel: string; message: string };

export type ClientMessage =
	| { type: 'hello'; deviceId: string; browserId: string }
	| { type: 'cloud.recovery.acknowledge' }
	| { type: 'terminal.notice.acknowledge' }
	| { type: 'terminal.create'; projectId: string }
	| { type: 'terminal.create'; owner: 'drawer' }
	| { type: 'setup.install' | 'setup.signin' | 'setup.terminal'; agent: Agent; projectId?: string }
	| { type: 'terminal.submit'; terminalId: string; text: string }
	| { type: 'terminal.close'; terminalId: string }
	| { type: 'terminal.attach'; terminalId: string }
	| { type: 'terminal.resize'; terminalId: string; cols: number; rows: number }
	| { type: 'terminal.focus'; terminalId: string }
	| { type: 'terminal.detach'; channel: number }
	| { type: 'chat.create'; projectId: string; rig: string }
	| { type: 'chat.create'; owner: 'drawer'; rig: string }
	| { type: 'assistant.enable'; rig: string }
	| { type: 'assistant.rig'; assistantId: string; rig: string; revision: number }
	| { type: 'thread.create'; assistantId: string; title: string; rig?: string; temporary?: boolean }
	| { type: 'thread.open'; threadId: string }
	/** Replaces the Chat the Thread has, `chatId`, with one in a new Session that gets only `handoff`. */
	| { type: 'thread.renew'; threadId: string; chatId?: string; rig: string; handoff?: string; revision?: number }
	| { type: 'thread.earlier'; threadId: string; key: SessionKey; before?: number }
	| { type: 'chat.handoff'; chatId: string; rig: string; focus: string }
	| { type: 'chat.handoff.cancel'; chatId: string }
	| { type: 'chat.move.project'; chatId: string; projectId: string }
	| { type: 'chat.move'; chatId: string; branch: string; moveChanges: boolean }
	| { type: 'chat.restart'; chatId: string }
	| { type: 'chat.fork'; chatId: string; index?: number; rig?: string; draft?: string }
	| { type: 'chat.rig'; chatId: string; rig: string }
	| { type: 'chat.recover'; chatId: string; token: string; fork: boolean }
	| { type: 'chat.continue'; chatId: string; rig: string; index?: number; text?: string; images?: Image[] }
	| ({ type: 'chat.open'; key: SessionKey; item?: number; query?: string } & ({ projectId: string } | { owner: 'drawer' }))
	| { type: 'sessions.list'; projectId: string; requestId?: string; limit: number; cursor?: string }
	| { type: 'sessions.search'; searchId: string; projectId: string; query: string }
	| { type: 'sessions.preview'; previewId: string; key: SessionKey; item?: number }
	| { type: 'sessions.dismiss'; key: SessionKey }
	| ({ type: 'chat.render.error'; chatId: string; message: string } & ({ index: number } | { artifact: string }))
	| { type: 'chat.send'; chatId: string; text: string; queue: boolean; images?: Image[] }
	| { type: 'chat.unqueue'; chatId: string; index: number; revision: number }
	| { type: 'chat.shell'; chatId: string; command: string }
	| { type: 'chat.close' | 'chat.detach' | 'chat.interrupt'; chatId: string }
	| { type: 'compute.cancel'; chatId: string; jobId: string }
	| { type: 'compute.resolve'; chatId: string; jobId: string }
	/** `from` is an item the first page must reach back to. */
	| { type: 'chat.attach'; chatId: string; from: number }
	| { type: 'chat.earlier'; chatId: string; before: number }
	| { type: 'chat.sideQuestion'; chatId: string; question: string }
	| { type: 'chat.sideQuestion.cancel' | 'chat.sideQuestion.dismiss'; chatId: string }
	| { type: 'chat.expand'; chatId: string; index: number }
	| { type: 'ping' }
	| { type: 'chat.answer'; chatId: string; requestId: string; answer: Answer }
	| { type: 'chat.run'; chatId: string; command: Builtin; value?: string | number }
	| { type: 'projects.list' }
	| { type: 'project.open'; path: string; create?: string }
	| { type: 'project.close'; projectId: string }
	| { type: 'project.reorder'; order: string[] }
	| { type: 'picker.list'; requestId: string; path?: string }
	| { type: 'device.view'; chatIds: string[]; epics: string[] }
	| ({ type: 'search.start' } & Search)
	| { type: 'epics.subscribe'; projectId: string }
	| { type: 'pr-reviews.subscribe'; projectId: string }
	| { type: 'ticket.start'; projectId: string; epic: string; ticket: number; rig: string }
	| { type: 'lsp.switch'; projectId: string; on: boolean }
	| { type: 'lsp.open' | 'lsp.close'; channel: string }
	| { type: 'lsp'; channel: string; message: string }
	| { type: 'update.apply'; version: string; endsTerminals: boolean; interrupts: string[] };

type Listener = {
	message?(message: ServerMessage): void;
	output?(channel: number, bytes: Uint8Array): void;
};

export type Connection = 'connected' | 'reconnecting';

export type Device = {
	readonly connection: Connection;
	send(message: ClientMessage): void;
	input(channel: number, data: string): void;
	listen(listener: Listener): () => void;
	open(): void;
	close(): void;
};

const OUTPUT = 1;
const INPUT = 2;
const FIRST_RETRY = 500;
const LAST_RETRY = 5000;
const FIRST_PATIENCE = 3000;
const LAST_PATIENCE = 6000;
const HELLO_WITHIN = 10000;
const PONG_WITHIN = 1500;
const RACE_AFTER = 250;

export function deviceId(): string {
	let id = sessionStorage.getItem('deviceId');
	if (!id) {
		id = crypto.randomUUID();
		sessionStorage.setItem('deviceId', id);
	}
	return id;
}

let claimed: Promise<void> | undefined;

function holdDeviceLock(id: string) {
	void navigator.locks.request(`stampede-device-${id}`, () => new Promise<void>(() => {}));
}

export function claimDeviceId(): Promise<void> {
	return (claimed ??= new Promise((resolve) => {
		const existing = sessionStorage.getItem('deviceId');
		if (typeof navigator !== 'undefined' && navigator.locks) {
			if (!existing) {
				const id = crypto.randomUUID();
				sessionStorage.setItem('deviceId', id);
				holdDeviceLock(id);
				resolve();
				return;
			}
			void navigator.locks.request(`stampede-device-${existing}`, { ifAvailable: true }, (lock) => {
				if (lock) {
					resolve();
					return new Promise<void>(() => {});
				}
				const fresh = crypto.randomUUID();
				sessionStorage.setItem('deviceId', fresh);
				holdDeviceLock(fresh);
				resolve();
			});
			return;
		}
		const channel = new BroadcastChannel('stampede-windows');
		const token = crypto.randomUUID();
		let ready = false;
		let occupied = false;
		channel.onmessage = ({ data }) => {
			if (data.type === 'probe' && data.deviceId === deviceId() && (ready || token < data.token)) {
				channel.postMessage({ type: 'occupied', token: data.token });
			} else if (data.type === 'occupied' && data.token === token) occupied = true;
		};
		channel.postMessage({ type: 'probe', deviceId: deviceId(), token });
		setTimeout(() => {
			if (occupied) sessionStorage.setItem('deviceId', crypto.randomUUID());
			ready = true;
			resolve();
		}, 50);
	}));
}

export function browserId(): string {
	let id = localStorage.getItem('browserId');
	if (!id) {
		id = crypto.randomUUID();
		localStorage.setItem('browserId', id);
	}
	return id;
}

/** Attaches a Chat from its latest page alone. */
export const LATEST = Number.MAX_SAFE_INTEGER;

type Prefetched = { sent: boolean; buffered: ServerMessage[]; timer?: ReturnType<typeof setTimeout> };
type PrefetchController = {
	prefetch(chatId: string): void;
	claim(chatId: string): { sent: boolean; buffered: ServerMessage[] } | undefined;
};

const prefetchers = new WeakMap<Device, PrefetchController>();
let early: Device | undefined;
let opened: Device | undefined;
let layout: Promise<unknown> | undefined;
let layoutForId: string | undefined;
let queuedPrefetch: string[] = [];

async function fetchLayoutJson(id: string): Promise<unknown> {
	const response = await fetch(`/api/devices/${id}/layout`);
	if (!response.ok) throw new Error('Could not load layout');
	return response.json();
}

/** Opens the connection and requests the saved layout while the page code is still loading; connect() and earlyLayout() then adopt them. */
export function preconnect(onLayout?: (saved: unknown) => void) {
	const existing = sessionStorage.getItem('deviceId');
	const claim = claimDeviceId();
	// Speculatively start the WebSocket handshake and layout GET immediately in parallel with Web Locks so reloads pay 0 ms lock wait.
	if (existing && !layout) {
		layoutForId = existing;
		layout = fetchLayoutJson(existing).catch(() => undefined);
	}
	if (!early) {
		early = establish(claim);
		early.open();
		opened = early;
	}
	claim.then(() => {
		const id = deviceId();
		if (layoutForId !== id) {
			layoutForId = id;
			layout = fetchLayoutJson(id).catch(() => undefined);
		}
		if (onLayout && layout) void layout.then((saved) => saved && onLayout(saved));
		for (const chatId of queuedPrefetch.splice(0)) prefetchers.get(early!)?.prefetch(chatId);
	});
}

export function prefetchChat(chatId: string) {
	const target = early ?? opened;
	if (target) prefetchers.get(target)?.prefetch(chatId);
	else if (!queuedPrefetch.includes(chatId)) queuedPrefetch.push(chatId);
}

export function claimPrefetchedChat(device: Device, chatId: string) {
	return prefetchers.get(device)?.claim(chatId);
}

export async function earlyLayout() {
	const parsed = layout;
	layout = undefined;
	const saved = await parsed;
	return saved === undefined ? fetchLayoutJson(deviceId()) : saved;
}

export function connect(): Device {
	const device = early ?? establish();
	if (!early) device.open();
	opened = device;
	early = undefined;
	return device;
}

export function establish(ready?: Promise<void>): Device {
	const listeners = new Set<Listener>();
	let socket: WebSocket | undefined;
	/** Dialed while `socket` has yet to answer a ping; the first to respond is kept. */
	let spare: WebSocket | undefined;
	let connection = $state<Connection>('connected');
	let delay = FIRST_RETRY;
	let patience = FIRST_PATIENCE;
	let dialed = 0;
	let retry: ReturnType<typeof setTimeout> | undefined;
	let deadline: ReturnType<typeof setTimeout> | undefined;
	let greeted = false;
	const renderErrors: Extract<ClientMessage, { type: 'chat.render.error' }>[] = [];
	let backlog: (ServerMessage | ArrayBuffer)[] | undefined = [];
	let flushing = false;
	let knownChats: Set<string> | undefined;
	const prefetched = new Map<string, Prefetched>();
	let off: (() => void)[] = [];

	function open() {
		if (off.length) return;
		off = [
			// A socket can outlive its network for minutes, so going offline drops it at once.
			on(window, 'offline', drop),
			on(window, 'online', wake),
			on(window, 'pageshow', (event) => event.persisted && wake()),
			on(document, 'visibilitychange', () => document.visibilityState === 'visible' && wake())
		];
		delay = FIRST_RETRY;
		patience = FIRST_PATIENCE;
		dial();
	}

	function openSocket() {
		const ws = new WebSocket(new URL('/ws', location.href.replace(/^http/, 'ws')));
		ws.binaryType = 'arraybuffer';
		return ws;
	}

	function dial() {
		clearTimeout(retry);
		greeted = false;
		dialed = Date.now();
		const ws = spare ?? openSocket();
		spare = undefined;
		socket = ws;
		const opened = () => {
			const greet = () => {
				if (socket !== ws || ws.readyState !== WebSocket.OPEN) return;
				send({ type: 'hello', deviceId: deviceId(), browserId: browserId() });
				awaitReply(HELLO_WITHIN);
			};
			if (ready) void ready.then(greet);
			else greet();
		};
		awaitReply(patience);
		ws.onmessage = ({ data }: MessageEvent<string | ArrayBuffer>) => {
			const frame: ServerMessage | ArrayBuffer = typeof data === 'string' ? JSON.parse(data) : data;
			if (!(frame instanceof ArrayBuffer) && frame.type === 'hello') {
				greeted = true;
				knownChats = new Set(frame.chats.map((chat) => chat.id));
				flushRenderErrors();
				connection = 'connected';
				delay = FIRST_RETRY;
				patience = FIRST_PATIENCE;
				for (const [chatId, entry] of prefetched) {
					if (knownChats.has(chatId)) {
						entry.buffered = [];
						entry.sent = true;
						send({ type: 'chat.attach', chatId, from: LATEST });
					} else {
						clearTimeout(entry.timer);
						prefetched.delete(chatId);
					}
				}
			}
			// The Host broadcasts before it answers hello, so only hello shows a new socket works.
			if (greeted) {
				clearTimeout(deadline);
				dismissSpare();
			}
			if (prefetched.size && !(frame instanceof ArrayBuffer) && 'chatId' in frame && typeof frame.chatId === 'string') {
				const entry = prefetched.get(frame.chatId);
				if (entry && (frame.type === 'chat.items' || frame.type === 'chat.request' || frame.type === 'chat.resolved' || frame.type === 'chat.capabilities' || frame.type === 'chat.sideQuestions')) {
					entry.buffered.push(frame);
				}
			}
			if (backlog) backlog.push(frame);
			else deliver(frame);
		};
		ws.onclose = drop;
		ws.onopen = opened;
		if (ws.readyState === WebSocket.OPEN) opened();
	}

	function deliver(frame: ServerMessage | ArrayBuffer) {
		if (!(frame instanceof ArrayBuffer)) {
			if ((frame.type === 'hello' || frame.type === 'host.changed') && frame.host) rememberHost(frame.host);
			if (frame.type === 'config.changed') loadConfig();
			for (const listener of listeners) listener.message?.(frame);
			return;
		}
		const view = new DataView(frame);
		if (view.getUint8(0) !== OUTPUT) return;
		const bytes = new Uint8Array(frame, 5);
		for (const listener of listeners) listener.output?.(view.getUint32(1), bytes);
	}

	// A mobile socket can hang while connecting or die without closing, so one the server leaves unanswered is replaced.
	function awaitReply(within: number) {
		clearTimeout(deadline);
		deadline = setTimeout(() => {
			if (!greeted) patience = Math.min(patience * 2, LAST_PATIENCE);
			replace();
		}, within);
	}

	// Proving that a sleeping phone's socket died takes longer than replacing it.
	function race() {
		spare = openSocket();
		spare.onopen = replace;
		spare.onclose = () => (spare = undefined);
		awaitReply(PONG_WITHIN - RACE_AFTER);
	}

	function dismissSpare() {
		if (!spare) return;
		spare.onopen = spare.onclose = null;
		spare.close();
		spare = undefined;
	}

	function hangUp() {
		if (!socket) return;
		// A closing socket still delivers frames, which would otherwise answer for its replacement.
		socket.onopen = socket.onmessage = socket.onclose = null;
		socket.close();
	}

	function drop() {
		hangUp();
		connection = 'reconnecting';
		clearTimeout(deadline);
		clearTimeout(retry);
		retry = setTimeout(dial, delay);
		delay = Math.min(delay * 2, LAST_RETRY);
	}

	function reopen() {
		hangUp();
		dial();
	}

	function replace() {
		connection = 'reconnecting';
		reopen();
	}

	function wake() {
		// Waking fires several events, and redialing on each would discard a handshake already under way.
		const dialing = !greeted && socket && socket.readyState <= WebSocket.OPEN;
		if (spare || (dialing && Date.now() - dialed < FIRST_PATIENCE)) return;
		delay = FIRST_RETRY;
		patience = FIRST_PATIENCE;
		if (!greeted || socket?.readyState !== WebSocket.OPEN) return reopen();
		send({ type: 'ping' });
		socket.onclose = replace;
		clearTimeout(deadline);
		deadline = setTimeout(race, RACE_AFTER);
	}

	function flushRenderErrors() {
		if (!renderErrors.length || socket?.readyState !== WebSocket.OPEN) return;
		for (const report of renderErrors.splice(0)) socket.send(JSON.stringify(report));
	}

	function send(message: ClientMessage) {
		if (message.type === 'chat.render.error' && (!greeted || socket?.readyState !== WebSocket.OPEN)) {
			const queued = renderErrors.filter((report) => report.chatId === message.chatId);
			const duplicate = queued.some((report) => 'index' in report
				? 'index' in message && report.index === message.index
				: 'artifact' in message && report.artifact === message.artifact);
			if (queued.length < 5 && !duplicate) renderErrors.push(message);
			return;
		}
		if (socket?.readyState !== WebSocket.OPEN) return;
		if (message.type !== 'hello') flushRenderErrors();
		socket.send(JSON.stringify(message));
		if (message.type === 'chat.send') deliver({ type: 'chat.sent', chatId: message.chatId, text: message.text, queue: message.queue, images: message.images?.length ?? 0 });
	}

	function input(channel: number, data: string) {
		const bytes = new TextEncoder().encode(data);
		const frame = new Uint8Array(5 + bytes.length);
		const view = new DataView(frame.buffer);
		view.setUint8(0, INPUT);
		view.setUint32(1, channel);
		frame.set(bytes, 5);
		if (socket?.readyState === WebSocket.OPEN) socket.send(frame);
	}

	// Messages that arrive before anyone listens wait until the listeners registered in the same mount have all subscribed.
	function listen(listener: Listener) {
		listeners.add(listener);
		if (!flushing) {
			flushing = true;
			queueMicrotask(() => {
				const queued = backlog ?? [];
				backlog = undefined;
				queued.forEach(deliver);
			});
		}
		return () => listeners.delete(listener);
	}

	function close() {
		off.forEach((listener) => listener());
		off = [];
		for (const entry of prefetched.values()) clearTimeout(entry.timer);
		prefetched.clear();
		clearTimeout(retry);
		clearTimeout(deadline);
		dismissSpare();
		hangUp();
		connection = 'reconnecting';
	}

	const api: Device = {
		get connection() {
			return connection;
		},
		send,
		input,
		listen,
		open,
		close
	};

	prefetchers.set(api, {
		prefetch(chatId) {
			if (prefetched.has(chatId)) return;
			if (greeted) {
				if (!knownChats?.has(chatId)) return;
				const entry: Prefetched = { sent: true, buffered: [] };
				entry.timer = setTimeout(() => {
					if (prefetched.delete(chatId)) send({ type: 'chat.detach', chatId });
				}, 3000);
				prefetched.set(chatId, entry);
				send({ type: 'chat.attach', chatId, from: LATEST });
			} else {
				const entry: Prefetched = { sent: false, buffered: [] };
				entry.timer = setTimeout(() => {
					const stale = prefetched.get(chatId);
					if (stale && prefetched.delete(chatId) && stale.sent) send({ type: 'chat.detach', chatId });
				}, 3000);
				prefetched.set(chatId, entry);
			}
		},
		claim(chatId) {
			const entry = prefetched.get(chatId);
			if (!entry) return undefined;
			clearTimeout(entry.timer);
			prefetched.delete(chatId);
			return { sent: entry.sent, buffered: entry.buffered };
		}
	});

	return api;
}
