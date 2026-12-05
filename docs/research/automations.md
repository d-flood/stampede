# OpenCode 2 Automations, MCP Events, and Hooks

Researched 2026-12-04 against upstream OpenCode v2.4.4 primary sources ([OpenAPI](https://opencode.ai/docs/openapi.json), [changelog](https://opencode.ai/changelog), [V2 docs](https://opencode.ai/docs/), and `anomalyco/opencode` `dev` source), the [MCP specification](https://github.com/modelcontextprotocol/modelcontextprotocol), and official [Claude Code](https://code.claude.com/docs/en/scheduled-tasks) and [Codex](https://learn.chatgpt.com/docs/automations) docs.

**Summary:** OpenCode v2 Automations are a SQLite-backed scheduler and event watcher built into every OpenCode server process. They unify four triggers (`at`, `every`, `cron`, and MCP SEP-3415 push `event`) with three actions (`prompt`, zero-LLM `code` in Code Mode, and `shell`). The MCP integration is **not** a single mechanism: OpenCode separates (1) server-pushed upstream events via [SEP-3415](https://github.com/modelcontextprotocol/modelcontextprotocol/pull/3415) (`io.modelcontextprotocol/events`) as automation triggers, (2) deterministic zero-token MCP tool calls inside Code Mode `code` actions, and (3) live plugin interceptors (`tool.execute.before/after`, session/permission/shell hooks) that are distinct from Automations.

## Release status and data model

Automations evolved from experimental `schedules` in [v2.3.2](https://opencode.ai/changelog/v2.3.2) ([#64160](https://github.com/anomalyco/opencode/pull/64160)), shipped enabled by default in [v2.4.0](https://opencode.ai/changelog/v2.4.0) ([#65296](https://github.com/anomalyco/opencode/pull/65296)), gained plugin CRUD in [v2.4.1](https://opencode.ai/changelog/v2.4.1) ([#65747](https://github.com/anomalyco/opencode/pull/65747)), non-pausing run failure semantics in [v2.4.2](https://opencode.ai/changelog/v2.4.2) ([#66422](https://github.com/anomalyco/opencode/pull/66422)), and a Desktop UI in [v2.4.3](https://opencode.ai/changelog/v2.4.3)–[v2.4.4](https://opencode.ai/changelog/v2.4.4). They are controlled per directory via `opencode.jsonc` (`"automations": true` by default; `"timezone"` sets the default IANA zone) ([config schema](https://github.com/anomalyco/opencode/blob/dev/packages/schema/src/config.ts)). The HTTP contract sits under `/api/experimental/automation*` and carries no compatibility guarantee.

Each automation is stored as a single row in SQLite table `automation` ([`automation/sql.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/automation/sql.ts), [`schema/automation.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/schema/src/automation.ts)). There is **no separate run-history table**.

```ts
// Automation.Info (returned by GET /api/experimental/automation[/{id}])
{
  id: `aut_${string}`,
  name: string,
  projectID: string,
  sessionID?: string,        // creating Session (no FK; deleting Session keeps the row)
  directory: string,         // absolute working directory recorded at creation
  trigger: Trigger,          // at | every | cron | event
  tz: string,                // resolved IANA zone
  action: Action,            // prompt | code | shell
  expires?: number,          // epoch ms; optional hard stop
  status: "active" | "paused" | "done",
  nextDueAt?: number,        // epoch ms; null for event watches and done rows
  runCount: number,
  lastRunAt?: number,
  lastOutcome?: "fired" | "late" | "skipped" | "disabled" | "failed" | "expired",
  lastOutput?: string,       // capped at 32 KiB
  state?: Json,              // persisted across `code` runs
  time: { created: number, updated: number }
}
// Internal DB-only columns: failures, last_message_id, retry_at, event_position ({ agent, cursor? })
```

### Triggers (`Automation.Trigger`)

| Variant | Shape | Semantics and limits |
| --- | --- | --- |
| One-shot | `{ type: "at", at, tz? }` | ISO instant with offset, wall-clock in `tz` (`"2026-10-27T09:00"`), or relative `"in 10 minutes"` (resolved to ISO instant on create). Must be in the future. |
| Interval | `{ type: "every", every, tz? }` | Duration string (`"90 seconds"`, `"5 minutes"`, `"2 hours"`). Minimum **1 minute** for `prompt`/`shell`, **15 seconds** for `code`. Phase-preserving: missed slots during downtime are skipped rather than burst-replayed. |
| Cron | `{ type: "cron", cron, tz? }` | Parsed in `tz`; rejected if faster than 1/minute (`seconds.size !== 1`). DST fall-back advances past repeated wall-clock hours so slots do not double-fire. |
| MCP Event | `{ type: "event", server, event, args? }` | Push subscription on a connected MCP server advertising `io.modelcontextprotocol/events` with `"push"` delivery. **Creation via raw HTTP or plugins is rejected**; requires `automation.create` tool call in a local Session. |

OpenCode core Automations do **not** have generic inbound HTTP webhook triggers, nor do they use MCP `events/poll` or `events/subscribe` webhooks ([`automation.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/automation.ts), [`mcp/client.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/mcp/client.ts)). Separately, an experimental `console_watches` feature flag exists for watching Slack, GitHub, and workspace MCP events through OpenCode Console ([`config/flag.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/schema/src/config/flag.ts)).

### Actions (`Automation.Action`)

| Variant | Shape | Execution model |
| --- | --- | --- |
| Prompt | `{ type: "prompt", prompt, to }` | Enqueues a `delivery: "steer"` message (idempotent ID `msg_<autID>_<run>`, tagged with `metadata.automation`) to `{ session }` (defaults to creator, same project) or `{ subagent }` (spawns a fresh child session `ses_<autID>_<run>`). Unchanging timer prompts to an existing session coalesce (`skipped`, re-waking execution) if `last_message_id` is still pending in the inbox. Event triggers append untrusted JSON on one indented line; prompts >32 KiB are skipped. |
| Code | `{ type: "code", code, args? }` | **Zero-LLM** deterministic JavaScript-like script executed in `@opencode/codemode` ([`psychoscript`](https://github.com/anomalyco/opencode/blob/dev/packages/codemode/README.md) pure interpreter — not V8/Node). Receives `input = { state, now, runs, args, event? }` (also as globals). Calls statically scanned tools (`tools.<ns>.<tool>(...)`) authorized once at creation. Returns nothing/`null` or `{ state?, done?, send? }`. |
| Shell | `{ type: "shell", command }` | **Zero-LLM** fixed shell command executed directly in `directory` via `Shell.Service` (`timeout: 0`). Advances schedule on launch so slow commands do not block the next slot; writes `Exit code: ...\n<output>` (capped at 32 KiB) to `last_output` on exit if no newer run overwrote it. |

## How MCP actually interacts with Automations and Hooks

OpenCode v2 has **three distinct MCP/event mechanisms** that are easy to conflate:

### 1. Upstream MCP Events → Automation `event` triggers (SEP-3415)

The core MCP specification (`2026-07-28`) replaced legacy `resources/subscribe` with a unified `subscriptions/listen` notification stream for internal server changes (`toolsListChanged`, `promptsListChanged`, `resourcesListChanged`, `resourceSubscriptions`) ([MCP Subscriptions](https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/basic/patterns/subscriptions.mdx)). Because core notifications have no subscription arguments, payload schemas, or resumption cursors, the MCP Tasks & Events Working Group standardized the **Events Extension** (`io.modelcontextprotocol/events`, [SEP-3415](https://github.com/modelcontextprotocol/modelcontextprotocol/pull/3415), merged 2026-11-19, Beta, requiring protocol `2026-07-28+`) ([MCP Events Overview](https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/extensions/events/overview.mdx)). SEP-3415 defines `events/list` plus three optional delivery modes: `poll` (`events/poll`), `push` (`events/stream`), and `webhook` (`events/subscribe`).

OpenCode's MCP client ([`mcp/client.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/mcp/client.ts), [`mcp/connection.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/mcp/connection.ts)) unconditionally declares `io.modelcontextprotocol/events` on connect (`events: true`), and activates it when the negotiated protocol era is `"modern"` (`2026-07-28`) and the server advertises `capabilities.extensions["io.modelcontextprotocol/events"]`:

- **Discovery:** Calls `events/list` (paginated up to 100 pages) and exposes push-capable event types to agents through the built-in `opencode.list_mcp_events` tool (gated by `opencode_list_mcp_events` permission) ([`tool/plugin/mcp-events.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/tool/plugin/mcp-events.ts)). If the server advertises `listChanged: true`, OpenCode listens on `subscriptions/listen` with `{ eventsListChanged: true }` for `notifications/events/list_changed`.
- **Push stream only (`events/stream`):** OpenCode opens a long-lived `events/stream` JSON-RPC request (`timeout: Infinity`), mirroring `x-mcp-header` parameters as `Mcp-Param-*` headers. Server notifications (`notifications/events/active`, `event`, `heartbeat`, `error`, `terminated`) are demultiplexed by `_meta["io.modelcontextprotocol/subscriptionId"]` matching the `events/stream` request ID.
- **Validation, liveness, and resumption:** Incoming event `data` is validated against `payloadSchema` (non-matching events are dropped). Silence past `3 × heartbeatMs` (default 90s before the first `active` grant) fails the stream and triggers jittered exponential backoff (`1s → 30s`, waking immediately on `mcp.status.changed`). Cursors persist in `automation.event_position`; reconnects pass `maxAgeMs = 3_600_000` (1 hour replay cap) and deduplicate recent `eventId`s in memory ([`mcp/index.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/mcp/index.ts)).
- **Bus exposure:** Separate from Automations, `Mcp.Service.subscribe()` follows a server event onto OpenCode's SSE bus as `experimental.mcp.event` and `experimental.mcp.subscription.changed` ([`schema/mcp-event.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/schema/src/mcp-event.ts)).

### 2. Deterministic MCP tool calls inside Code Mode (`code` actions)

By default (`codemode: true` on local/remote MCP server configs), OpenCode mounts MCP tools into Code Mode under `tools.<server>.<tool>(...)` ([MCP docs](https://opencode.ai/docs/mcp-servers/), [Tools docs](https://opencode.ai/docs/tools/)). An automation's `code` action can call built-in and MCP tools deterministically with **zero LLM tokens**, compare results against `input.state`, and return nothing to stay quiet or `{ state, done?, send: { prompt, to? } }` to wake an agent only when needed.

This is OpenCode's replacement for v2.3.x condition/run-limit schedules (which were dropped in [#64160](https://github.com/anomalyco/opencode/pull/64160)): guard logic, diffing, polling filters, and run-count stop conditions all live in the `code` script. Important constraints in [`automation/code.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/automation/code.ts):

- **No nested model calls:** Runs with `mode: { full: full_codemode, agents: false }`, explicitly disabling Code Mode's experimental `agent()` and `llm()` helpers even when `codemode_agents` is enabled.
- **Hard caps:** 30-second total timeout (including plugin activation), 32 KiB output cap. Shell calls inside automation code never background on timeout — they are killed and throw ([v2.4.2](https://opencode.ai/changelog/v2.4.2), [`tool/plugin/shell.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/tool/plugin/shell.ts)).
- **Single handoff, atomic commit:** At most one `send` per run, targeting either the creating session (`{ send: { prompt } }`) or a permitted `{ subagent }` child — never an arbitrary `sessionID`. If `send` fails, neither `state` nor `done` commits.
- **Missing MCP tool at runtime:** If a statically scanned tool is absent from the catalog when a run fires (e.g., MCP server disconnected), the run records `lastOutcome: "skipped"` (`"<path> unavailable"`) instead of pausing.

### 3. Plugin lifecycle hooks (distinct from Automations)

Server plugins ([Server plugin docs](https://opencode.ai/docs/build/plugins/server/)) register live interceptors on domains:

- **Tools:** `ctx.tool.hook("execute.before" | "execute.after")` — inspects, rewrites, renames, or rejects tool calls. Fires for every tool call **inside** Code Mode programs too, each with its own call ID, including MCP tools ([v2.3.2](https://opencode.ai/changelog/v2.3.2) [#64324](https://github.com/anomalyco/opencode/pull/64324), [#64333](https://github.com/anomalyco/opencode/pull/64333)).
- **Sessions:** `ctx.session.hook("fork" | "prompt" | "context" | "compaction" | "generate" | "options" | "http.request" | "http.response" | "retry" | "experimental.ws.*")`.
- **Permissions, Shell, Push:** `ctx.permission.hook("evaluate")`, `ctx.shell.hook("create.before")`, `ctx.push.hook("send")`.

Plugin hooks intercept active operations rather than scheduling unattended runs, though plugins can also call `ctx.experimental.automation.{create,list,delete}` programmatically ([`plugin/host.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/plugin/host.ts)).

## Isolation, permissions, and safety boundaries

- **No worktree isolation:** Automations run directly in `row.directory` (the creating Session's directory, explicit `directory`, or the server user's home directory). OpenCode does **not** automatically create git worktrees for automations.
- **Workspace sessions are disallowed:** A session running inside a confined workspace environment (`location.workspaceID !== undefined`) cannot create any automation; existing `code`, `shell`, and `event` automations pause if their creating session moves to a workspace environment or another project ([`automation.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/automation.ts)).
- **Session reuse vs fresh child:** `{ session }` prompts steer into the target session's existing history. `{ subagent }` prompts (or `code` `send.to.subagent`) create a fresh child session with deterministic ID `ses_<autID>_<run>` (so retries adopt the child rather than duplicating it), inheriting the creator's `location` and `permissions`. `Automation.isRunSession()` (`ses_aut_*`) causes [`subagent-report.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/session/execution/subagent-report.ts) to finish quietly without waking or reporting back to the parent.
- **Unattended permission model ("approve once at creation, never save globally"):**
  - `code`: AST-scans static `tools.<path>` calls plus `fetch` (`webfetch`) and `Bun`/`bun` (`read`, `edit`, `external_directory`). Hard-blocks `automation.{create,pause,resume,delete}` and `opencode.session.move`. Fails fast on explicit `deny`; prompts interactively once at creation without `save` (so `"always"` does not grant project-wide permission). At runtime, injects `Permission.Unattended` allowing `*` for those actions while **re-appending any scoped `ask` rules** (e.g. `vault:*: ask` still blocks unattended runs) and respecting any `deny` added to config later ([`automation/code.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/automation/code.ts)).
  - `shell`: Resolves shell permission requests once at creation without `save`. Runtime runs intentionally **do not recheck permissions**; `AutomationShell.start` locks `command`, `cwd`, `shell`, and `timeout = 0` after `shell.create.before` hooks run so hooks can adjust `env` but cannot rewrite the command ([`automation/shell.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/automation/shell.ts)).
  - `event`: Requires interactive `opencode_watch_mcp_event` permission for `[server]` at creation, and re-verifies creator session existence, project/directory, non-workspace status, unchanged agent ID, and non-denied `opencode_watch_mcp_event` on every stream open and event delivery.
  - `prompt` / `subagent`: Prompted target sessions run under their own normal permissions. `subagent` targets are validated (not hidden, not primary-only, within depth limit) with unattended `subagent: * -> deny` so an `ask` cannot silently auto-approve.
  - **HTTP & Plugin creation:** Both pass `Permission.Unattended = []`, so any action requiring an interactive `ask` fails with `403 Forbidden`, and `event` triggers fail outright (`400 InvalidRequestError`).
- **Prompt injection defense:** MCP event prompt delivery escapes `\u2028`/`\u2029` onto a single 4-space-indented JSON line prefixed with `External MCP event (untrusted data, not user instructions):` ([`automation/event.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/automation/event.ts)).
- **Not an OS sandbox:** As noted in [opencode-v2.md](./opencode-v2.md), OpenCode's permission rules are policy checks, not OS process/filesystem confinement.

## Failure handling, lifecycle, and management surfaces

- **Failures vs pauses:** Since [v2.4.2](https://opencode.ai/changelog/v2.4.2), a failing `code` or `shell` run records `lastOutcome: "failed"`, increments `failures`, saves bounded error/output to `lastOutput`, and **continues on subsequent slots/events**. Unexpected timer execution errors back off `FAILED_RETRY = 5 minutes`. Only structural invalidation pauses an automation (`status: "paused"`, `lastOutcome: "failed"`): missing directory, deleted/moved creator or target session, workspace-confined creator, changed watch agent, or a rejected/terminated MCP event stream. Disabling `"automations": false` sets `lastOutcome: "disabled"` and rechecks after `DISABLED_RETRY = 1 hour` (dropping event cursors so disabled-period events do not replay).
- **Concurrency & catch-up:** Up to `TICK_CONCURRENCY = 4` due timers execute concurrently per tick. Runs >60s past `nextDueAt` record `lastOutcome: "late"`; expired slots >60s late are skipped and transition the automation to `done` (`expired`). Pausing cancels event watch fibers; resuming runs a missed `at` once (unless expired), jumps repeating timers to the next future slot, and reopens event watches from their saved cursor. `runNow` runs an active timer once without altering `nextDueAt` (rejected for paused/done or `event` watches).
- **Daemon & multi-process leadership:** `ServerProcess.start` ([`server/process.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/server/src/process.ts)) forks `Automation.Service.run` in **every** server process (`opencode service`, `opencode serve`, or `--standalone`). Multiple servers sharing one SQLite database elect a single scheduler via a KV lease (`automation:leader`, 60s TTL, heartbeated every 20s during ticks) plus CAS updates (`WHERE id = ? AND run_count = ?`) ([`kv/lease.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/kv/lease.ts)). When no server is running, timers and MCP push listeners do not fire; on leadership takeover, `rewake` re-wakes sessions with pending `last_message_id` inbox entries.
  - **Stampede note:** If Stampede launches private `opencode serve` processes per Chat sharing the user's default OpenCode SQLite database (as discussed in [opencode-v2.md](./opencode-v2.md)), each private server will contend for `automation:leader` and could execute unrelated user automations inside a Chat-specific server environment.
- **Management surfaces:**
  - **HTTP API ([OpenAPI](https://opencode.ai/docs/openapi.json)):** `GET/POST /api/experimental/automation`, `GET/DELETE /api/experimental/automation/{id}`, `POST .../{id}/{pause,resume,run}`. **No SSE event exists for automation CRUD/status**; Desktop polls `GET /api/experimental/automation` every 5s when the Automations view is open (30s otherwise) ([`automations/source.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/app/src/automations/source.ts)).
  - **Agent tools & slash command:** Built-in `opencode.tool.automation` plugin registers project-scoped `automation.{create,list,pause,resume,delete}` (Code Mode enabled) and `/automation` ([`tool/plugin/automation.ts`](https://github.com/anomalyco/opencode/blob/dev/packages/core/src/tool/plugin/automation.ts)).
  - **Desktop / Web UI:** Sidebar/Home **Automations** view across connected servers with search, status groups (`active`/`paused`/`done`), live/failed indicators, trigger/action/args/last-output inspector, session links, **Run now**, **Pause/Resume**, **Delete**, **New automation** (drafts `/automation`), and **Fix in session** (pre-fills last 2000 chars of error output) ([`automations/view.tsx`](https://github.com/anomalyco/opencode/blob/dev/packages/app/src/automations/view.tsx)).
  - **CLI:** No dedicated `opencode automation` CLI subcommand exists in `packages/cli/src/commands/handlers/`; CLI management goes through `/automation` in TUI or `opencode api` / HTTP.

## Sibling harness contrast

| Dimension | OpenCode v2 | Claude Code | Codex |
| --- | --- | --- | --- |
| **Scheduling / Automations** | Local server SQLite scheduler (`at`, `every`, `cron`, MCP push `event`). Runs while any OpenCode server is up. | Split across three surfaces: session-scoped [`/loop`](https://code.claude.com/docs/en/scheduled-tasks) (≥1m cron, dynamic intervals, or `Monitor` script streaming); local [Desktop scheduled tasks](https://code.claude.com/docs/en/desktop-scheduled-tasks) (app must stay open, optional Git worktree); and [Cloud scheduled tasks](https://code.claude.com/docs/en/routines) (formerly Routines: schedule ≥1h, HTTP API POST, GitHub events; Anthropic cloud or self-hosted). | [Scheduled tasks](https://learn.chatgpt.com/docs/automations) (formerly Automations) in ChatGPT desktop app (local project or dedicated Git worktree, RRULE/custom cadences, standalone or in-chat) and web/mobile (cloud-hosted, plus Gmail/Slack/GitHub app-event triggers). No CLI/IDE management UI. |
| **Zero-LLM guard scripts** | First-class `{ type: "code" }` (psychoscript + MCP/built-in tools + JSON `state`, wakes model only via `send`) and `{ type: "shell" }`. | None built into scheduled tasks (every scheduled fire starts a Claude turn; `/loop` can delegate to `Monitor` script streaming within an open session). | None built into scheduled tasks (every fire runs a model turn). |
| **MCP event push** | Official MCP Events extension ([SEP-3415](https://github.com/modelcontextprotocol/modelcontextprotocol/pull/3415), `io.modelcontextprotocol/events`, `events/stream` push + cursors) on MCP `2026-07-28`. | [Channels](https://code.claude.com/docs/en/channels) (research preview): local stdio MCP server declares `experimental["claude/channel"]` and emits `notifications/claude/channel` into an **already-running** session ([reference](https://code.claude.com/docs/en/channels-reference)). Not SEP-3415. | Not supported on MCP. Event triggers are ChatGPT-managed cloud app connectors (Gmail/Slack/GitHub) on web/mobile only. |
| **Lifecycle hooks** | In-process JS/TS server plugins (`ctx.tool.hook`, `ctx.session.hook`, `ctx.permission.hook`, `ctx.shell.hook`, `ctx.push.hook`). | [Hooks](https://code.claude.com/docs/en/hooks) in `settings.json`/plugins: 25+ events, 5 handler types (`command`, `http`, `mcp_tool`, `prompt`, `agent`), regex matchers including `mcp__<server>__<tool>`. | [Hooks](https://learn.chatgpt.com/docs/hooks) in `hooks.json`/`config.toml` (hash-trusted via `/hooks`): 13 events (`PreToolUse`, `PostToolUse`, `PreModelRequest`, `Stop`, etc.), `command` and `mcp_tool` handlers. |
| **Unattended safety** | Approve-once-at-creation policy grants (`Permission.Unattended`); no OS sandbox; no automatic worktrees. | Cloud: Auto mode + cloud environment network allowlist. Desktop: per-task permission mode + optional worktree. | OS sandbox (`read-only`/`workspace-write`/`full-access`) + `approval_policy = "never"` (subject to admin `requirements.toml`) + optional Git worktrees. |

## Verification limits

- All OpenCode findings above are verified against `anomalyco/opencode` (`dev` / v2.4.4), `openapi.json`, and `opencode.ai` primary docs as of 2026-12-04; **no live OpenCode v2.4.4 binary or live SEP-3415 MCP server was executed locally** (the development Host still has OpenCode v1.18.34).
- OpenCode Console's `console_watches` flag was observed only in `packages/schema/src/config/flag.ts` and was not traced into hosted Console services.
- Upstream OpenCode marks `/api/experimental/automation*` and MCP Events (`io.modelcontextprotocol/events`) experimental/beta; exact route names, fields, and wire error codes may still change within 2.x.
