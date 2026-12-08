## 0.7.0

- Expanding the Project rail now opens the Attention list beside the Project icons: what needs attention on top, kept together by Project and worktree, then live Runs and every other open Chat, newest first, each on one row that names its Project.
- Attention rows show why Chats need attention and how long they have been waiting or done. Use the leader key followed by n to step through what needs attention, most urgent first.
- The Attention list explains paused and finished Runs, refused Landings and failed Cloud Setups, and opens their Tabs.
- Peek at a Chat from its Attention list row to read its latest message, answer what it waits on, or send a short reply without leaving your Tab. Press Space on a row or use its Peek button; on a phone, long-press the row.
- On a phone, Stampede opens to the Attention list, and Back from a Tab returns to the list. Notifications still open their Tab directly.
- A phone's Projects sheet shows the Attention list beside the Project icons, and the Attention list button gives way to a count on the collapsed rail's toggle and on a phone's Projects button. Turn push notifications on or off in Settings, General.
- HTML an Agent renders in a Chat or a canvas now shows its script error above the frame instead of silently leaving content missing.
- Script errors in a Chat’s rendered HTML cards and canvases are relayed to its Agent with your next message, once per render.

## 0.6.0

- **New Chat from here…** now offers Fork and Handoff: Fork continues the conversation with its full context from its latest finished turn, even mid-turn, on any Rig of the same Agent.
- Handoff now works mid-turn and from Dormant Chats without adding to the source Chat’s history. Cancelling a Handoff leaves the source turn running.
- History draws the current branch beside main: each commit's dot shows whether it is on main, pushed, or only on this computer, and main's newer commits appear in their own lane.
- Ask a Side question in any Chat with `/btw` or **Ask as side question**, even mid-turn: the answer appears in a card above the Composer without interrupting the turn or joining the conversation. Follow-ups see earlier answers, and each answer can be copied, inserted into the Composer or forked into a new Chat.

## 0.5.0

- When moving a Chat to a new worktree, choose whether to move its uncommitted changes or leave them in the original Project.
- Choose Copilot Fusion and its available effort levels in Rigs and Chats to let GitHub Copilot route and combine models for each task.
- The Git section shows checked-out submodules: pick one to stage, commit, push and browse its History, and see each submodule's new commits and changes beside the Project's. Diffs of files inside a submodule now compare against the submodule's own commit.
- Play and seek in audio and video files directly in Tabs, including MP3, MP4, and WebM. Media streams from the Host without loading the whole file into memory.
- Opening chat media or attached images in the installed app now shows them in a closable viewer instead of trapping you on a full-screen page.
- Reopening Stampede on a phone reconnects within seconds instead of sometimes staying on Reconnecting… until the app is restarted.
- OpenCode Chats no longer end a turn early, missing its last message, when the event stream reconnects just as the turn finishes.
- OpenCode 2 is now a full Stampede Agent: OpenCode Chats share one Stampede-managed daemon, use Stampede's tools, approvals and Subagents, participate in Epic Runs, fork, rewind conversations and file edits, run native `!` shell commands, refresh their context meters after compaction, and survive restarts. Their Sessions, including TUI ones, show in Session search, and OpenCode Rigs can draft commit messages and show Go and Console allowances in Usage.
- Restore Antigravity's timed-out Subagents after a restart when Stampede still has their delegation reports.
- Avoid Windows worktree removal failures caused by concurrent Git status reads.

## 0.4.1

- Installing Stampede on Windows now registers its sign-in Scheduled Task, and `stampede uninstall` no longer fails with a missing batch file.

## 0.4.0

- Google Antigravity Rigs can now draft commit messages, and new Antigravity Rigs can delegate to other Rigs by default, in line with Google's updated terms. Existing Rigs retain their tool settings.
- Experimental native Windows 11 (24H2 and later) x64 Hosts now support Windows Projects, Terminals, Chats, Epics and Runs. Configure the Terminal shell in `config.toml`; Editor saves preserve existing line endings, and Codex interpreter commands display the full command.

## 0.3.0

- The Composer's working comet now glows softly above its top edge instead of being cut off by the transcript's fade.
- The Launchpad shows Rig cards again in place of its composer, so a new Chat always starts in the full Composer with slash commands, file references and the real model picker. Terminal, Browser and Open file are now cards too.
- Clean up macOS Tailscale previews reliably on exit.
- Ship signed macOS binaries for Apple Silicon and Intel, with `install.sh`, `launchd` user service management, and self-updating Releases on macOS 13 and later.
- Show each model's full display name and version in live Chat model pickers across all Agents, and label Claude Code's default option with the concrete model it resolves to (such as `Default (Opus 5.5)`).

## 0.2.0

- Support pinned language servers, native system font discovery, Cloud Host creation from Apple Silicon, and holder detection during updates on macOS.
- Open Project now lists folders in your home folder by default, skipping hidden ones; choose other locations in Settings → Projects.
- Usage meters in the sidebar now stretch to fill the available width.

## 0.1.1

- Fix Copilot billing usage sometimes reverting to an older amount after a Chat turn.
- Fix Stampede failing to start ever again if it was stopped during its very first start.

## 0.1.0

- The first public Release of Stampede: install it on Linux with one command, and update it from Settings with one click.
