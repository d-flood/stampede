# OpenCode Chats share a Stampede-managed daemon and an HTTP MCP route

Stampede runs one detached OpenCode server per unique Rig environment and serves `stampede_chat` to it over a loopback HTTP MCP route, routing calls by OpenCode's session metadata and hiding disallowed tools with per-session permission deny rules.

- Sharing one server avoids paying ~150–300 MiB and duplicating user MCP servers per open Chat or parallel Run Ticket, and keeping it detached lets active turns survive Stampede restarts (stopping after an idle grace period once all its Chats close).
- Pooling by Rig environment (excluding per-Chat storage variables sent per session) isolates custom provider credentials and config without spawning redundant servers for default Rigs.
- OpenCode's MCP registry is directory-scoped rather than session-scoped, so per-Chat `stampede chat-tools` registrations (used by other Agents in `chats/html.rs`) would overwrite each other; routing one loopback HTTP MCP endpoint by session metadata with session-level deny rules restores per-Chat isolation.
- Rejected: one `opencode serve` process per Chat, because of the RAM and duplicated MCP overhead across multiple Chats.
- Rejected: attaching to the user's `opencode service`, because registering `stampede_chat` there leaks Stampede tools into TUI sessions and lets `opencode service restart` kill active Chats.
