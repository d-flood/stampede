# OpenCode 2 as a Stampede Agent

Researched against primary sources (`github.com/anomalyco/opencode` tag `v2.4.4`, `opencode.ai/docs/*.md`, `registry.npmjs.org`) and **live-verified on 2026-12-04** against the installed `/home/david/.opencode/bin/opencode` (`v2.4.4`) and its live OpenAPI 3.1.0 schema (`GET /openapi.json`, 162 paths, 590 schemas, 100 SSE event types).

**Decision:** Drive OpenCode V2 from Rust over its **native V2 HTTP/SSE wire protocol** (the exact same Effect `HttpApi` contract wrapped by `@opencode/client` and `@opencode/sdk`) against a **Stampede-managed detached shared daemon** pooled per unique Rig environment, serving `stampede_chat` over a Bearer-authenticated loopback Streamable HTTP MCP route with session-level `stampede_chat_<tool>` permission deny rules ([ADR 0008](../adr/0008-chats-speak-agent-wire-protocols.md), [ADR 0025](../adr/0025-opencode-shares-a-stampede-daemon-and-http-mcp.md)).

---

## 1. SDK, Package & Transport Landscape

| Package / Surface | Version | What it actually is | Stampede fit |
| --- | --- | --- | --- |
| **`@opencode/sdk`** | `2.4.4` | Official V2 **embedded JS/TS host** ([docs](https://opencode.ai/docs/build/sdk.md)). Runs `@opencode/server` in-memory via Effect `HttpApi` with no TCP socket. Adds programmatic in-process plugins (registry transforms, runtime hooks like `permission.evaluate` / `tool.execute.*` / `session.http.request`), per-session-key `instances: { key, configure }`, custom `fetch`, and defaults to `database: { path: ":memory:" }`. | Only worth introducing a JS/Node/Bun sidecar if Stampede specifically needs in-process plugins or single-process multi-instance isolation. Otherwise violates [ADR 0002](../adr/0002-rust-server.md) / [ADR 0008](../adr/0008-chats-speak-agent-wire-protocols.md). |
| **`@opencode/client`** | `2.4.4` | Official V2 **network TS client** ([docs](https://opencode.ai/docs/build/client.md)), generated from the same Effect `HttpApi` contract as `/openapi.json` (plus Node-only `@opencode/client/service` daemon discovery). Unwraps HTTP response envelopes (`{ data, cursor }`). | Same wire protocol Rust can speak directly with `reqwest` + `serde` (already in `Cargo.toml`). No JS runtime needed. |
| **Native HTTP/SSE (`opencode serve --stdio`)** | `2.4.4` | Direct wire contract behind both `@opencode/client` and `@opencode/sdk`. | **Recommended.** Zero JS runtime, full feature parity (precise before-message forks, durable log, native diffs/shell/rewind, model/variant catalog, runtime MCP). |
| **`opencode acp`** | `2.4.4` | ACP v1 over newline-delimited JSON-RPC stdio ([docs](https://opencode.ai/docs/cli/acp.md)); spawns an in-process server, exits on stdin EOF. Supports load/resume/list/delete/close, whole-session fork only, `elicitation.form`, compaction/usage RFDs, `_session/steering` (`packages/cli/src/acp/agent.ts`). | Viable fallback if V2 HTTP proves too churny, but loses before-message fork, durable event replay, post-prompt child-session updates, and full typed transcript. MCP servers added via ACP are still directory-scoped. |
| **`@opencode-ai/sdk` (incl. `/v2`) & `opencode-ai`** | `1.19.6` | **LEGACY V1 ONLY — DO NOT USE.** Despite exporting `./v2/*`, this is V1's second-generation client against the V1 API ([migrate-v1](https://opencode.ai/docs/migrate-v1.md)). True V2 packages all live under `@opencode/*`. | Reject. Also verify `opencode --version` ≥ `2.0.0` so V1 binaries are refused clearly. |

### API stability warning

OpenCode V2 (`v2.0.0` 2026-09-11 → `v2.4.4` 2026-12-03, 54 releases) is actively evolving with **no wire stability guarantee yet**: `/openapi.json` declares `info.version: "0.0.1"` (`"Experimental HttpApi surface for selected instance routes."`), marks core resource groups experimental, and has shipped breaking/behavioral changes in both minor and patch releases (e.g., `v2.2.7` stopped waiting up to 5s for plugins in `agent.list`/`integration.list`/`usage.limits`; `v2.3.0` made all Subagents background-only; `v2.4.0` defaulted MCP to probing protocol `2026-07-28`). Keep all wire structs encapsulated inside `chats/opencode.rs` and test against recorded fixtures + a live smoke check.

---

## 2. Live-Verified `v2.4.4` Server Lifecycle, Storage & Isolation

Every claim below was empirically verified against `/home/david/.opencode/bin/opencode` (`v2.4.4`) in isolated temporary XDG directories and cross-checked with `packages/cli/src/server-process.ts`, `packages/core/src/database/database.ts`, and `packages/util/src/global-roots.ts`:

### Process lifecycle: `opencode serve --stdio`
- Spawning `opencode serve --stdio --hostname 127.0.0.1 --port 0` with `OPENCODE_PASSWORD=<random>`:
  1. Binds an ephemeral loopback port and prints one machine-readable JSON line to stdout: `{"url":"http://127.0.0.1:<port>"}`.
  2. Reads `OPENCODE_PASSWORD` (fallback `OPENCODE_SERVER_PASSWORD`) and **immediately strips both env vars from `process.env`** so child shells/tools/MCP servers cannot inherit the server secret (`packages/cli/src/server-process.ts#L109-L245`).
  3. Enforces HTTP Basic Auth with fixed username `opencode` (`401 {"_tag":"UnauthorizedError"}` verified on unauthenticated `GET /api/info`).
  4. **Shuts down cleanly on stdin EOF** (verified: exited with code `0` in `31ms` when stdin closed), preventing orphaned server processes if Stampede crashes.

### Storage, XDG paths & SQLite concurrency
- OpenCode V2 stores sessions, durable events, credentials, instructions, and saved permissions in **SQLite** (`opencode.db`), **not** JSON files.
- `packages/util/src/global-roots.ts` uses XDG conventions falling back to `os.homedir()` on **all platforms — Linux, macOS, AND Windows** (not `~/Library` or `%APPDATA%`):
  - Data / DB: `$XDG_DATA_HOME/opencode/opencode.db` (default `~/.local/share/opencode/opencode.db`, overridable via `OPENCODE_DB`).
  - Config: `$OPENCODE_CONFIG_DIR` or `$XDG_CONFIG_HOME/opencode` (default `~/.config/opencode`).
  - State / Cache: `$XDG_STATE_HOME/opencode`, `$XDG_CACHE_HOME/opencode`.
- Verified live: `PRAGMA journal_mode` = `wal` (`synchronous=NORMAL`, `busy_timeout=5000`, `foreign_keys=ON`, `0o600` on POSIX).
- **Verified multi-server sharing:** Two concurrent `opencode serve --stdio` processes sharing the same `XDG_DATA_HOME` and project directory both created sessions cleanly with zero lock errors, and Server 2 immediately saw Server 1's session via `GET /api/session?directory=...` as well as its persisted `instructions/entries`.
- **Caveat to watch:** Schema bootstrap/migration in `database.ts` uses an in-process Semaphore rather than a cross-process file lock; avoid racing two cold-start private servers on a brand-new uninitialized DB without handling transient startup retries.

### Per-Chat MCP & environment isolation (empirically verified)
- **Location query format trap:** Location-scoped endpoints use OpenAPI `deepObject` style: `?location[directory]=<url-encoded-abs-path>`, **not** `?location=<path>` (the latter returns `400 Expected object at ["location"]`).
- **MCP runtime registration (`PUT /api/experimental/mcp/{server}?location[directory]=...`):**
  - Request body is `{"config": { "type": "local", "command": [...], "environment": {...}, "disabled": false, "codemode": false, "protocol": "legacy" }}`; returns `204 No Content`.
  - **Verified isolated per process:** Registering `stampede_chat` on Server 1 appeared in Server 1's `GET /api/mcp?location[directory]=...` and was **completely absent (`[]`)** in Server 2 against the same directory and `XDG_DATA_HOME`. Runtime MCP registrations live in server memory, not SQLite!
  - Setting `codemode: false` exposes native direct tools instead of JS Code Mode; setting `protocol: "legacy"` avoids V2.4's `2026-07-28` probe (which docs warn spawns an extra short-lived process for older local stdio servers).
  - OpenCode automatically injects MCP `initialize` instructions into the model's system prompt wrapped in `<mcp_instructions><server name="...">...</server></mcp_instructions>`, and attaches `_meta["ai.opencode/sessionID"]` on tool calls.
- Because each live Chat owns its own `opencode serve --stdio` process, Rig launch `env` (`OPENCODE_CONFIG_CONTENT`, provider keys, etc.) and per-Chat `stampede_chat` MCP bindings cannot leak across simultaneous Chats in the same Project, while sessions remain naturally visible in the user's shared `opencode.db` and TUI.

### Startup catalog timing race (empirically verified)
- Immediately after `serve --stdio` emits `{"url": ...}` (`t=0.0s`), `GET /api/agent` and `GET /api/provider` return `[]` (`v2.2.7` stopped blocking these routes on plugin load).
- Within ~300–500ms, `GET /api/event` emits `server.connected`, `: heartbeat`, `project.updated`, `integration.updated`, `provider.updated`, `model.updated`, `agent.updated`, `command.updated`, `skill.updated`, `artifact.updated`, after which `/api/agent` returns all 7 built-in agents and `/api/model` returns the full catalog (88 models across 4 connected providers on this Host).
- **Implication:** Always subscribe to `GET /api/event` first and refresh models/agents on `model.updated` / `provider.updated` / `agent.updated` (and for `rigs::options`, wait briefly for `model.updated` or query `GET /api/model` which still waits on provider plugins).

---

## 3. Native V2 API Mapping to Stampede Capabilities

All paths and schemas verified against live `v2.4.4` `/openapi.json`:

| Stampede capability | Verified V2 endpoint & contract notes |
| --- | --- |
| **Readiness / version** | `GET /api/info` → `{ version, pid, hostname, urls, paths, capabilities }`. Also check `opencode --version` ≥ `2.0.0`. |
| **Start / resume Session** | `POST /api/session` with `{ location: { directory }, id?, parentID?, agent?, model?, metadata?, permissions? }` → `{ data: Session.Info }`. Resuming addresses an existing `sessionID` directly; `GET /api/session/{id}` + `GET /api/session/{id}/message` loads history. |
| **List / search Sessions** | `GET /api/session?directory=&parentID=&archived=&limit=&cursor=` → `{ data: Session.Info[], cursor: { previous, next } }`. Filter by exact Project directory. |
| **Prompt & attachments** | `POST /api/session/{id}/prompt` with `{ id?, text, files?, agents?, skills?, metadata?, delivery?: "steer" \| "queue", resume? }` → `{ data: Session.Inbox.User }` (enqueued, **not** completed). `files[]` accepts `{ uri }` with `file:` URLs, `data:` URLs, or `media:` refs up to 20 MB. Note: sending defaults to `"steer"` unless `"queue"` is specified. |
| **Queue / steer / inbox** | `GET /api/session/{id}/inbox`, `PATCH .../inbox/{inboxID}` (change `delivery`), `DELETE .../inbox/{inboxID}`. Preserve Stampede's central Composer queue (dispatched on `Event::Status(Done)`) and use `delivery: "steer"` when steering an active turn. |
| **Interrupt** | `POST /api/session/{id}/interrupt`. Do not delete sessions on Chat close. |
| **Title** | `PATCH /api/session/{id}` (`{ title }`); live updates arrive via `session.renamed`. |
| **Models, variants & speed** | `GET /api/model?location[directory]=...` (returns `id`, `providerID`, `name`, `variants[]` with `settings.reasoningEffort`, `limit: { context, output }`, `capabilities.input`, `experimental.speed`), `GET /api/model/default`, `GET /api/provider`. Switch via `POST /api/session/{id}/model` (`{ providerID, id, variant? }`). Wire model ID as `providerID/id` (matching OpenCode CLI syntax). |
| **Agents & permission modes** | `GET /api/agent?location[directory]=...` returns primary visible agents `build` (default) and `plan`, subagents `general`/`explore`, and hidden internal agents `compaction`/`title`/`summary`. Switch primary agent via `POST /api/session/{id}/agent`. |
| **Permissions** | Ordered `Permission.Ruleset` (`[{ action, resource, effect: "allow" \| "ask" \| "deny" }]`), **last matching rule wins** (default base is `allow *:*` with `ask` on `*.env*`; `external_directory` is allowed by default — **not** an OS sandbox). Apply per-session ruleset on `POST /api/session` / `PATCH /api/session/{id}`; children inherit it. Pending prompts: `GET /api/session/{id}/permission`, `permission.asked` / `permission.replied`; reply via `POST /api/session/{id}/permission/{requestID}/reply` (`decision: "once" \| "always" \| "reject"`, optional `message`). `always` persists project-wide in SQLite; `reject` rejects all pending requests in the session. |
| **Forms / Questions** | `GET /api/session/{id}/form`, `form.created` / `form.replied` / `form.cancelled`; reply `POST /api/session/{id}/form/{formID}/reply` or cancel `DELETE /api/session/{id}/form/{formID}`. Supports string, number, integer, boolean, multiselect, external fields. (Stampede's own `ask_questions` MCP tool also works via `stampede_chat`.) |
| **Fork** | `POST /api/session/{id}/fork` with `{ before?: <messageID> }` (returns `400 empty_session` on empty sessions). `Session.Info` sets **both** `parentID` and `fork: { sessionID, boundary: { type: "before" \| "through", messageID } }` — check `fork.is_some()` to distinguish forks from Subagents! **Gotcha:** `session.forked` inherits `instructions` entries from the source session, so Stampede must overwrite its key on the new fork. |
| **Native Rewind & Diffs** | `POST /api/session/{id}/revert/stage` (`{ messageID, files?: bool }`) + `POST /api/session/{id}/revert/commit` (and `DELETE .../revert`). Turn diffs via `GET /api/session/{id}/diff?from=&to=`. |
| **Native Shell (`!`)** | `POST /api/session/{id}/shell` (`{ id?, command }`), emits `session.shell.started`/`ended` and records `Session.Message.Shell` — or reuse `chats/shell.rs` if preferred for streaming consistency. |
| **Compaction & context** | `POST /api/session/{id}/compact` (`{ id?, delivery? }`), `GET /api/session/{id}/context`, events `session.compaction.started/delta/ended/failed`, transcript `Session.Message.Compaction`. Per `compaction-context-reporting.md`, emit fresh `Event::Meters(Some(Context { used, window, cache }), ...)` on `session.compaction.ended` / next `session.usage.updated` so the meter never stays stale. |
| **Keyed instructions & synthetic context** | `GET/PUT/DELETE /api/experimental/session/{id}/instructions/entries[/{key}]` (persisted in SQLite, survives compaction, injected at next model step without busting prompt cache). `POST /api/session/{id}/synthetic` injects non-user model-visible context. |
| **Live events vs. Durable log** | **Global SSE (`GET /api/event?types=...`):** raw `data: {...}` lines + `: heartbeat` comments, **volatile** (no replay). Contains all 100 event types including streaming deltas (`session.text.delta`, `session.reasoning.delta`, `session.tool.input.delta`, `session.tool.progress`), `permission.*`, `form.*`, `session.idle`, and child-session events.<br>**Durable per-session SSE (`GET /api/experimental/session/{id}/log?after=<seq>&follow=true`):** replays `Session.Event.Durable` + `{"type":"log.synced","aggregateID":...,"seq":N}`. Includes structural lifecycle/message/tool/compaction/usage events, **not** deltas, permissions, forms, or child sessions. Use `/api/event` for live streaming + `/api/session/{id}/message`, `/api/session/active`, `/permission`, `/form` (or `/log`) for reconnect repair. |
| **Subagents & Agent status** | Since `v2.3.0`, Subagents always run in background child sessions (`parentID` set, `fork == null`), reporting back as `<background-result kind="subagent">` when idle. Track active descendants (and their pending permissions/forms) before emitting `Event::Status(Status::Done)`. `GET /api/session/active` lists currently executing session IDs. |
| **Usage & meters** | `Session.Info` and `session.usage.updated` expose `cost` (USD) and `tokens: { input, output, reasoning, cache: { read, write } }`; model `limit.context` supplies context window. `GET /api/experimental/usage/limits` returns only OpenCode Console workspace budgets / OpenCode Go allowance (`null` when signed out — verified live), not arbitrary provider rolling windows. Leave provider quota unknown when `null`. |
| **Commit drafting (`rigs::ask`)** | `POST /api/experimental/generate/text` (`{ prompt, model? }` → `{ data: { text } }`) is a stateless, tool-free generation endpoint (verify live that it runs with no tools/MCP/project prompts), or `opencode run --standalone --archived --format json` in an isolated temp dir with `OPENCODE_DISABLE_PROJECT_CONFIG=1`. |

---

## 4. Installation, Discovery & Auth Across Platforms

- **Install methods** ([intro docs](https://opencode.ai/docs/index.md)):
  - Unix (`curl -fsSL https://opencode.ai/v2/install | bash`) installs to **`~/.opencode/bin/opencode`** (verified on this Host: `/home/david/.opencode/bin/opencode`, added to `PATH`). Also `brew install anomalyco/tap/opencode-v2` and `npm i -g @opencode/cli` (plus `bun`/`pnpm`/`yarn`).
  - **Windows:** Official V2 docs state **Windows package managers (winget/scoop/choco) are not supported**. Toolkit hint on Windows should point to `npm install -g @opencode/cli` (or standalone `.zip` release).
- **Auth:** Owned by OpenCode (`opencode auth login`, stored in `opencode.db`, plus provider env vars). Stampede never reads or copies credentials.
- **Readable paths:** Because OpenCode's default ruleset allows `external_directory`, verify `$STAMPEDE_SCRATCH` and `<data_dir>/media` remain readable under any stricter Stampede permission mode by appending explicit `allow` rules for `super::readable(&data_dir, &env)`.

---

## 5. Stampede Codebase Touchpoint Blueprint

Cross-checked against `copilot` (`d4e22fb`+) and `antigravity` (`8a37a18`+) commit histories:

### Rust backend (`crates/stampede/src/`)
1. **`config.rs`**:
   - Add variant to `enum Agent` (L254–261). **Serde gotcha:** `#[serde(rename_all = "kebab-case")]` turns `OpenCode` into `"open-code"` — use `Opencode` (or `#[serde(rename = "opencode")]`) so config/wire ID is `"opencode"`.
   - Bump `Agent::ALL` (L264) to `[Agent; 5]`; update `Agent::name` (L266), `Agent::modes` (L276), `Agent::chat_modes` (L285), `Rig::starter` (L155), `Rig::settings` (L176). Keep `Config::seed_rigs` (L527) Claude+Codex only.
2. **`chats/opencode.rs` (new driver)** modeled on `chats/copilot.rs` & `chats/antigravity.rs`:
   - Spawn `opencode serve --stdio --hostname 127.0.0.1 --port 0` via `processes::spawn_agent_async` + `programs::resolve` (`OPENCODE_CLI_PATH` override, default `"opencode"`), `kill_on_drop(true)`.
   - Background startup (`connect_background` / `boot` pattern) for fresh interactive Chats (`chat.agent_session.is_none() && chat.duty.is_none()`), buffering early `Action`s with `Event::Activity(Some("Starting…"))` and leaving the tab open with `Notice::Error` on boot failure.
   - Register `html::SERVER` (`"stampede_chat"`) via `PUT /api/experimental/mcp/stampede_chat?location[directory]=...` with `codemode: false`, `protocol: "legacy"`, `html::config(&data_dir, &chat_id)`. Recognize `ask_questions`, `render_html`, `render_media`, `stage_command`, `delegate_to_rig` (including `super::presents`, `delegation::Replay`, `Driver::delegated`).
   - Implement `Driver` (`chats.rs:695–707`), translate V2 SSE + projected `Session.Message.Info` into one shared `Item` projection for both live and dormant transcripts, emit `Event::Meters`, `Event::Capabilities`, `Event::Settings`, `Event::Status`, `Event::Request`/`Resolved`, `Event::Title`.
   - Implement `opencode::options`, `opencode::ask`, `opencode::fork` (if enabled), and `opencode::Catalogue` (read-only list + snapshot running `transform_item` & `trim_snapshot`).
3. **`chats.rs`**:
   - Declare `pub(crate) mod opencode;` (L1–12).
   - Add to `Chats::interrupts` (L1164) since private per-Chat servers stop on Stampede restart.
   - Dispatch in `Chats::start` (L1283), `Chats::resume` (L1620), `Chats::fork` (L1763), `Chats::adopt_dormant` (L1323, if native fork enabled), and `chats::usage` (L2555). Leave Cloud Host gate (L1261) Claude+Codex only.
4. **`rigs.rs`**:
   - Dispatch `opencode::options` in `options()` (L26–64, mapping models, `variants` → efforts, and `experimental.speed` if present) and `opencode::ask` in `ask()` (L134–163).
5. **`chats/sessions.rs`**:
   - Add `store_variable` (L269: `Some("XDG_DATA_HOME")` — or `OPENCODE_DB` if set), `store` (L279: canonical `opencode` data dir), `apply_store` (L310), and `Catalogue::OpenCode` in `scan_cli` (L604–652).
6. **`install.rs` (L199) & `install/windows.rs` (L278)**:
   - Add `"OpenCode"` (`"OPENCODE_CLI_PATH"`, `"opencode"`) to Unix & Windows `toolkit_report()`.
7. **Zero-change Rust files** (driven generically by `Agent::ALL` / `Driver`): `lib.rs`, `usage.rs`, `runs.rs`, `epics.rs`, `device.rs`, `cli.rs`, `git/actions.rs` (already rejects non-Cloud agents on Cloud Hosts).

### Frontend (`web/`)
1. **`web/src/lib/config.svelte.ts`**: add `'opencode'` to `Agent` union (L25) and `defaultMode` map (L440). Leave `runsOn` (L465) Claude+Codex for Cloud Hosts.
2. **`web/src/lib/chat/sessions.ts`**: import `OpenCode from '~icons/simple-icons/opencode'` (already available in `@iconify-json/simple-icons`) and add to `logos` and `agentNames` (L3–9).
3. **`web/vite.config.ts`** (L8): optionally add `opencode` to `brandColors` (or leave monochrome `currentColor`).
4. **`web/src/lib/shell/Usage.svelte`** (L18): add `{ agent: 'opencode', label: 'OpenCode', Logo: logos.opencode }` if OpenCode Console/Go usage limits will be surfaced (automatically hidden when empty).
5. **`web/src/lib/chat/Rewind.svelte`** (L24): only update if enabling `capabilities.rewinds_files` for OpenCode's native `revert/stage`+`commit`.
6. **Zero-change UI surfaces:** `RigEditor.svelte`, `Settings.svelte`, `Launchpad.svelte`, `ChatComposer.svelte`, `ChatView.svelte`, `Tab.svelte`, `device.svelte.ts`.

### Tests, Docs & Changeset
- Fake executable `crates/stampede/tests/fake/opencode` (minimal Python HTTP/SSE fake server implementing `--stdio`, `/api/info`, `/api/event`, `/api/model`, `/api/agent`, `/api/session/*`, `/api/experimental/mcp/*`) + fixtures in `crates/stampede/tests/fixtures/chats/opencode/`.
- Register `"opencode"` in Windows fake launchers & env scrubbing: `crates/stampede/tests/common/mod.rs` (L164, L174) and `web/e2e/fixtures.ts` (L52).
- Add `crates/stampede/tests/chat_opencode.rs` (registered in `integration.rs`), extend `tests/git.rs` + `tests/chat_delegation.rs` + `web/e2e/rigs.spec.ts` (`@desktop`), update `docs/adr/0008-chats-speak-agent-wire-protocols.md`, and add `.changeset/<name>.md` (`bump: minor`).

---

## 6. Settled Architecture Decisions (Epic `opencode`)

Verified against `anomalyco/opencode` `v2.4.4` source and settled in [ADR 0008](../adr/0008-chats-speak-agent-wire-protocols.md) and [ADR 0025](../adr/0025-opencode-shares-a-stampede-daemon-and-http-mcp.md):

1. **Shared Stampede-managed detached daemon (not per-Chat, not user's `opencode service`):** One detached `opencode serve` per unique Rig `env` (stripping `STAMPEDE_SCRATCH`/`STAMPEDE_CACHE`/`CARGO_TARGET_DIR`, sent via `PUT /api/session/{id}/environment`), `OPENCODE_DISABLE_FILEWATCHER=1`, persisted `0600` state so turns survive Stampede restarts, and a 10-minute idle shutdown once all Chats on that pool close.
2. **Loopback Streamable HTTP `stampede_chat` MCP & session tool hiding:** Registered per Project directory via `PUT /api/experimental/mcp/stampede_chat?location[directory]=...` (`type: "remote"`, `headers: { Authorization: "Bearer ..." }`, `oauth: false`, `codemode: false`, `protocol: "legacy"`). Routes in-process via `_meta["ai.opencode/sessionID"]` (walking `parentID` for Subagents). Verified in `packages/core/src/tool.ts`: session-level `permissions` deny rules (`{ action: "stampede_chat_<tool>", resource: "*", effect: "deny" }`) **hide** individual denied tools from the model's tool list (and `McpInstructions.load` omits `<mcp_instructions>` if all tools of a server are denied). Native `question` is similarly denied when Stampede's `ask_questions` is enabled; Run Chats share one unified `epic` tool validated by `chat.duty`.
3. **Modes & approvals:** `Agent::modes()` = `["default", "plan", "full-access"]` on Rigs and in-Chat; approvals map to `once`/`reject` via existing `RequestCard` (`allow_rules: false`).
4. **v1 scope:** Core Chat, MCP, Subagents, History/Catalogue (over the shared daemon), Rigs, `/compact`, commit drafting (`POST /api/experimental/generate/text`, verified stateless and tool-free), plus Native Fork, Native Rewind with files (generalizing `Rewind.svelte` to `capabilities.rewindsFiles`), Native `!` Shell, and Console/Go Usage windows (`GET /api/experimental/usage/limits`).
