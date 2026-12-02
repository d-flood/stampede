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
