# Chats speak each Agent's wire protocol from Rust, not through the official SDKs

TUI sharing and handoff are superseded by [ADR 0011](0011-rigs-run-only-chats.md). Chats still use these wire protocols.

The server drives Claude Code through its SDK's stdio protocol in a holder process per Chat, and drives Codex as a client of the `codex app-server` daemon.

- Both Agents are native binaries that speak these protocols directly, so no Node runs (ADR 0002).
- Claude's SDK is a library that spawns one process per session over stdio with no reattach, so a holder keeps a Chat alive across server restarts, as Terminals do (ADR 0005).
- Codex's daemon keeps threads running while clients come and go, and the TUI attaches to the same daemon, so a Chat and a TUI can share one live thread.
- Google Antigravity is driven over ACP via `agy acp` in a holder process per Chat, like Claude Code, so active turns, tools, and pending permission prompts survive server restarts; losing the holder falls back to respawning `agy acp` and calling `session/load`.
- OpenCode (v2+) is driven over its native HTTP/SSE API against a Stampede-managed detached shared daemon ([ADR 0025](0025-opencode-shares-a-stampede-daemon-and-http-mcp.md)), so active turns survive Stampede restarts without a JS runtime.
- Accepted cost: Claude's protocol has no published spec beyond the SDK's types; the Codex daemon and OpenCode's V2 HTTP API are experimental, and restarting a daemon ends its running turns.
- Rejected: the official TypeScript SDKs (`@opencode/sdk`, Claude's, Codex's), because they need a JS runtime or omit approvals, streaming deltas, and edit diffs; rejected `opencode acp`, because it lacks before-message forks, durable logs, and post-prompt child-session updates.
- Rejected: running Codex in a holder too, because it gives up live sharing with the TUI.
