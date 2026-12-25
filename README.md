# Stampede

A self-hosted IDE for directing AI coding agents, served from your development machine and used from a browser on any computer or phone.

## Requirements

- Linux on `x86_64` or `aarch64` with `glibc` 2.28 or later (roughly distributions from 2019 on), a systemd user session, `curl`, `tar`, and `sha256sum`
- macOS 13 or later on Apple Silicon (`arm64`) or Intel (`x86_64`) (`curl`, `tar`, and `shasum` are included with macOS)
- Windows 11 24H2 or later on x64 with Git for Windows
- Optional Toolkit programs: Agent CLIs such as [Claude Code](https://claude.com/claude-code) or [Codex](https://github.com/openai/codex), `gh` for GitHub pull requests, and [Tailscale](https://tailscale.com) to reach the Host from other Devices

A Host must be a single-user computer: Stampede does not ask for a sign-in, and everyone with an account on the Host can reach it.

## Install Stampede Work

Use the [command-line installer](#install) with `--work` on Linux, macOS or Windows.
For an Applications or Start menu shortcut, use the desktop installer on macOS 13+
or Windows 11 24H2+ (x64).

macOS:

```sh
curl -fsSL https://github.com/d-flood/stampede/releases/latest/download/install-work.sh | sh
```

Windows (PowerShell):

```powershell
irm https://github.com/d-flood/stampede/releases/latest/download/install-work.ps1 | iex
```

The scripts verify the Release signature and install the app in your Applications
folder on macOS or add a Start menu shortcut on Windows. Open Stampede Work to install the local service and launch the web client.
If Stampede is already installed, the shortcut uses its existing service, port and Edition.
To use a Host on another computer,
open its [HTTPS address](#other-devices) in a browser.

**Open Stampede** starts the service if needed and looks for an installed
Stampede web app. Otherwise it tries Chrome, Edge, Brave, Vivaldi, Chromium
and finally your default browser. We recommend Chrome. Choose **Install Stampede**
to get a separate window and desktop shortcut, or continue in the browser.
You can also install later from your browser’s menu.

Closing the window or quitting the tray leaves the Host and Chats running.
Use **Stop service** or **Restart service** to control the Host. **Start tray at login**
controls the icon. The service starts independently.
To receive notifications, enable them in **Settings → General** in your browser.

On first launch, choose ChatGPT (Codex), Claude (Claude Code) or Google (Antigravity).
Work checks for existing Agents and sign-ins. If an Agent needs setup, select it to install
or update it and finish signing in with your provider in the browser on the Host.
You can skip setup and return to **Settings → Agents**. A desktop app alone may still
require a separate Agent installation or sign-in.

Use [Updating](#updating) to update the service and tray together.
**Update everything** applies Agent updates first.

The DMG and Windows setup executable are also available on [Releases](https://github.com/d-flood/stampede/releases/latest).
They are signed with Stampede's Release key, not Apple Developer ID or Windows
Authenticode; OS security prompts or policies may still apply.

## Install

Both Editions include the system tray on Windows, macOS and Linux desktops with a
StatusNotifier watcher. SSH sessions, WSL and headless systems skip it. The service
runs independently even if the tray cannot start.

```sh
curl -fsSL https://github.com/d-flood/stampede/releases/latest/download/install.sh | sh
```

On Linux and macOS the installer checks your platform and user session (`glibc` and `systemd` on Linux, macOS 13+ and `launchd` on macOS), downloads the newest Release for your OS and architecture over HTTPS, verifies its SHA-256 checksum, installs Stampede to `~/.local/lib/stampede/stampede` with a link at `~/.local/bin/stampede`, and registers and starts the `stampede` user service (`systemd` on Linux, `launchd` LaunchAgent on macOS) at `http://127.0.0.1:4580` (configuring Tailscale Serve if Tailscale is available). It finishes by printing the addresses to open and any missing or logged-out parts of the Toolkit.

The installer never runs `sudo`. If enabling linger (Linux) or Tailscale operator access requires elevated privileges, it prints the `sudo` commands so you can choose to run them yourself.

On Windows, run in PowerShell without administrator rights:

```powershell
irm https://github.com/d-flood/stampede/releases/latest/download/install.ps1 | iex
```

Pass `--no-tray` to skip the icon, `--work` to choose Stampede Work, or both.
For example, to install Work without a tray on Linux or macOS, run

```sh
curl -fsSL https://github.com/d-flood/stampede/releases/latest/download/install.sh | sh -s -- --work --no-tray
```

On Windows, run

```powershell
& ([scriptblock]::Create((irm https://github.com/d-flood/stampede/releases/latest/download/install.ps1))) --work --no-tray
```

See [docs/windows.md](docs/windows.md) for the Windows Host's installation, file locations and login task.

## Updating

An installed Host checks for newer Releases automatically. When a newer Release is available, **Settings → General** shows what changed and applies the Update with one click, verifying the Release's Ed25519 signature, keeping Terminals and Chats running across the restart, and restoring the previous Release if the new one fails to start. If a working Chat would stop mid-turn or a rare Update would end running Terminals and Chats, Stampede warns you before proceeding.

To apply an Update from a shell:

```sh
stampede update
```

To turn the Update check off, switch **Check for Updates** off in **Settings → General** or set `update_check = false` in `~/.config/stampede/config.toml`.

## Managing the service

```sh
stampede start
stampede stop
stampede status
stampede open
stampede tray
```

Follow service logs on Linux with:

```sh
journalctl --user -u stampede -f
```

On macOS:

```sh
tail -f ~/Library/Logs/stampede.log
```

## Other devices

- **Tailscale**: With Tailscale running, enable MagicDNS and HTTPS Certificates for your tailnet, then run `stampede install` (or the `tailscale serve` command the installer printed). Stampede is then served at `https://<machine>.<tailnet>.ts.net:8443`. Over the tailnet, a Host answers only its owner's Tailscale login plus any logins listed under `tailnet_users` in `~/.config/stampede/config.toml` (for example, `tailnet_users = ["user@example.com"]`). Tagged Tailscale nodes carry no login and are refused.
- **Reverse proxy or other VPN**: A Host answers only requests addressed to its own names. To reach Stampede through a reverse proxy or another VPN, list its address (`host` or `host:port`) under `addresses` in `~/.config/stampede/config.toml` (for example, `addresses = ["stampede.example.com"]`). Serve it over HTTPS so that app install, push notifications, and clipboard access work on a Device.

## Compute on other computers

**Settings → Compute → Computers** lists computers Agents may later run Compute jobs on. Each needs:

- An alias in `~/.ssh/config` (or `user@host`) that `ssh <alias>` reaches from this Host without a password or host-key prompt. Stampede uses your OpenSSH configuration, keys and `known_hosts` as they are, never prompts, and never forwards your SSH agent, X11, ports or Agent logins.
- Linux or macOS with `sh`, `uname`, `tar`, `mkdir`, `mktemp`, `chmod` and `rm`, and a writable `~/.cache/stampede-compute` (or under `$XDG_CACHE_HOME`). Stampede installs nothing there; no Stampede, Agent or login is needed.

**Check** connects once to confirm the platform, the commands and a private scratch folder, then removes what it created. It reports an unknown alias, an untrusted host key, a refused sign-in, an incompatible shell or platform, missing commands, an unwritable folder or a timeout. Changing the alias clears the last check.

Under **Repositories**, turn a computer on for a repository to let its Chats, including its linked and Ticket Worktrees, run jobs there; another clone needs its own permission. Each job sends a copy of the worktree's submitted files (never ignored files or Git history) to a fresh folder under `~/.cache/stampede-compute`, runs the command with `sh` there, returns its log and requested outputs, then removes the folder. Changing a computer's alias or removing it withdraws every repository's permission and stops its jobs. A job also needs `find`, `wc`, `cat`, `mv`, `ps`, `tr`, `sleep`, `head`, `dirname`, `ls`, `du` and `df` there.

Repeated jobs reuse build output. Each slot on a destination keeps its own cache, in `~/.cache/stampede-compute-cache` on a computer and in Stampede's data folder on this Host, separate for each Host, repository clone, destination and platform. A job's command gets its slot's cache as `CARGO_TARGET_DIR`, and no other job uses that cache until it ends or, if it may still run, until it's confirmed stopped. Submitted files are dated when the job starts, so Cargo rebuilds the repository's own crates and reuses compiled dependencies. Downloads reuse each tool's usual cache on that computer, such as `~/.cargo/registry` or the pnpm store. Source, temporary files, logs and outputs stay with the job, and Cargo's `target/tmp` is cleared between jobs. Before each job, Stampede removes idle caches unused for `cache_max_age_days` and, least recently used first, beyond `compute_cache_max_gib` (16 GiB by default), both under `[storage]` in `~/.config/stampede/config.toml`. When free space there is below `min_free_gib`, it removes every idle cache and the job builds without one. This Host's caches are also trimmed with Stampede's other temporary storage; delete the folder on a computer to remove them at once.

If the connection drops after a command starts, Stampede reconnects to stop it, never reruns it and tells the Agent whether retrying is safe. When it can't confirm the command stopped, after a lost connection or a restart of this Host, the job shows as uncertain in the Chat's Tray and keeps one of that computer's slots while Stampede keeps checking. Once you've made sure it stopped, **Mark stopped** frees the slot.

**Jobs at a time** limits how many Compute jobs, from every Project and Run, run at once on this Host and on each computer; it defaults to one. An Agent's job goes to the first allowed destination with a free slot, this Host first, then computers in the order you added them, skipping any that lack a capability it requires or run a different shell. An Agent can also pin a job to `local` or a computer, which then waits only for that one. A job nothing allowed matches fails at once rather than waiting; otherwise it waits in submission order, and a job waiting for a busy GPU doesn't hold up others. If a computer can't take an automatic job before its command starts, such as when it's unreachable, the job moves once to another match; a job that may have started is never rerun. Lowering a limit lets running jobs finish; raising it starts waiting jobs. Limits count only Compute jobs from this Host, not other load on the computer.

Capabilities such as `cuda` or `gpu-24gb` are labels you declare for this Host or a computer so Agents can require suitable hardware; Agents can also require a platform such as `linux`. Stampede doesn't verify them. Commands run there with that account's privileges and its private folder isn't a sandbox, so use a dedicated account. Adding or checking a computer doesn't let any repository use it.

## Uninstalling

```sh
stampede uninstall
```

Removes the user service (`systemd` on Linux, `launchd` LaunchAgent on macOS, Scheduled Task on Windows), any Tailscale Serve route Stampede configured, linger if Stampede enabled it (Linux), and the installed program, while keeping your data and configuration.

To also remove Stampede's data and configuration:

```sh
stampede uninstall --purge
```

## Platforms

- Linux on `x86_64` and `aarch64` is supported.
- macOS 13 and later on Apple Silicon (`arm64`) and Intel (`x86_64`) is supported; see [docs/macos.md](docs/macos.md).
- Windows 11 24H2 and later on x64 is supported natively; see [docs/windows.md](docs/windows.md). Windows Hosts do not yet support Desktop or language servers. Codex Chats end when Stampede stops and can resume from their Session. After a reboot the Host is down until you log in to Windows.
- For Linux Projects on a Windows computer, use a WSL2 Host; see [docs/wsl2.md](docs/wsl2.md).

## Privacy

Stampede collects no telemetry.

The requests Stampede makes without being asked happen only while a Device is connected (or, for Usage windows, while a Run is live):

- **Update check**: fetches `release.json` and its signature from GitHub Releases when a Device connects and every 30 minutes after that. Stampede Work also checks each installed Agent's version against its provider's release service (OpenAI, Anthropic or Google). Turn it off in **Settings → General → Check for Updates** or with `update_check = false` in `~/.config/stampede/config.toml`.
- **Auto-fetch**: runs `git fetch --quiet origin` for each open Project with an `origin` remote when a Device connects and every 30 minutes after that (it never pulls). Turn it off in **Settings → General → Check origin** or with `auto_fetch = false` in `~/.config/stampede/config.toml`.
- **Compute computers**: Stampede connects to a computer in **Settings → Compute** only when you press **Check**, or to run, stop and clean up a job sent there for a repository you allowed, including checking an uncertain job until it confirms it stopped.
- **Agent Usage windows**: asks each Agent that has a configured Rig for its Usage windows through that Agent's CLI when a Device connects and every 5 minutes after that (no model call is made). Removing all Rigs for an Agent in **Settings → Rigs** (or setting `rig = []` in `~/.config/stampede/config.toml`) stops checking that Agent's Usage windows.

## Feedback

Issues are welcome. Pull requests are not accepted for now.

Report security vulnerabilities privately through [SECURITY.md](SECURITY.md).

## License

Dual-licensed under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option.

## Building from source

To build Stampede from source, run it in development, or run its checks, see [docs/development.md](docs/development.md).
