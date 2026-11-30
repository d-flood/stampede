# Running Stampede on macOS

Stampede ships signed macOS Releases for Apple Silicon (`arm64`) and Intel (`x86_64`) starting with v0.3.0, installed with the same script as Linux and managed as a `launchd` LaunchAgent.

## Requirements

- macOS 13 (Ventura) or later on Apple Silicon (`arm64`) or Intel (`x86_64`)
- An active macOS graphical user login session (`launchctl print "gui/$(id -u)"` must succeed; do not run the installer under `sudo`, `su`, or a headless SSH session when the user is not logged in at the Mac)
- `curl`, `tar`, and `shasum` (all included with macOS)
- Optional Toolkit programs: Agent CLIs such as [Claude Code](https://claude.com/claude-code), [Codex](https://github.com/openai/codex), GitHub Copilot (`copilot`), or Google Antigravity (`agy`), `gh` for GitHub pull requests, and [Tailscale](https://tailscale.com/download/macos) to reach the Host from other Devices

A Host must be a single-user computer: Stampede does not ask for a sign-in, and everyone with an account on the Host can reach it.

## Install

Run the same install script as Linux:

```sh
curl -fsSL https://github.com/d-flood/stampede/releases/latest/download/install.sh | sh
```

The installer checks your macOS version, architecture, and user login session, downloads the latest `stampede-aarch64-macos.tar.gz` or `stampede-x86_64-macos.tar.gz` Release over HTTPS, verifies its SHA-256 checksum with `shasum`, installs Stampede to `~/.local/lib/stampede/stampede` with a symlink at `~/.local/bin/stampede`, and runs `stampede install` to register and start the `io.github.d-flood.stampede` LaunchAgent at `http://127.0.0.1:4580` (and configure Tailscale Serve if `tailscale` is on `PATH`). It never runs `sudo`.

Pass options for `stampede install` after `--`, for example to skip Tailscale setup or pick a custom port:

```sh
curl -fsSL https://github.com/d-flood/stampede/releases/latest/download/install.sh | sh -s -- --local-only --port 4580
```

### Add `~/.local/bin` to `PATH`

macOS's default `zsh` configuration does not include `~/.local/bin` on `PATH`. Add it to `~/.zshrc` and open a new shell (or run `source ~/.zshrc`) so the `stampede` command works everywhere:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
```

The LaunchAgent records your shell's `PATH` when `stampede install` runs. If you install Homebrew packages, Agent CLIs, or `tailscale` after installing Stampede, rerun `stampede install` from a shell with the updated `PATH` so the running Host picks them up.

### Signing and Gatekeeper

Release archives are signed with Ed25519 (`minisign`) and verified by Stampede during Updates rather than Apple Developer ID notarization. Installing with `curl ... | sh` (and updating with `stampede update` or **Settings → General**) avoids macOS's `com.apple.quarantine` extended attribute, so Gatekeeper does not block Stampede from starting. If you download a Release archive manually in a web browser, clear quarantine on the extracted binary before running it:

```sh
xattr -d com.apple.quarantine ~/.local/lib/stampede/stampede
```

## Managing the service

```sh
stampede start
stampede stop
stampede status
stampede open
```

Follow service logs (combined stdout and stderr) with:

```sh
tail -f ~/Library/Logs/stampede.log
```

Uninstall the LaunchAgent, any Tailscale Serve route Stampede configured, and the installed program while keeping data and configuration:

```sh
stampede uninstall
```

Also remove Stampede's data, configuration, and log file:

```sh
stampede uninstall --purge
```

### File locations on macOS

| Purpose | Path |
| --- | --- |
| Installed binary | `~/.local/lib/stampede/stampede` (previous Release kept at `stampede.previous`) |
| CLI symlink | `~/.local/bin/stampede` |
| LaunchAgent plist | `~/Library/LaunchAgents/io.github.d-flood.stampede.plist` |
| Service log | `~/Library/Logs/stampede.log` |
| Data directory | `~/.local/share/stampede` |
| Configuration | `~/.config/stampede/config.toml` |
| Custom Ghostty themes | `~/.config/ghostty/themes` |

## Other Devices (Tailscale on macOS)

Stampede invokes `tailscale` from `PATH` for Tailscale Serve setup, status checks, tailnet login authorization, and Browser previews.

- **Standalone or Mac App Store Tailscale app**: The GUI app bundles the CLI at `/Applications/Tailscale.app/Contents/MacOS/Tailscale` and does not add `tailscale` to `PATH` automatically. A shell `alias` in `~/.zshrc` is not visible to Stampede or its LaunchAgent. Enable CLI integration in Tailscale's settings (Standalone app) or symlink the CLI into `~/.local/bin`:

  ```sh
  mkdir -p ~/.local/bin
  ln -s /Applications/Tailscale.app/Contents/MacOS/Tailscale ~/.local/bin/tailscale
  ```

  With the Standalone or Mac App Store app, `tailscale serve` proxies local ports without `sudo tailscale set --operator=$USER`.
- **Homebrew (`brew install tailscale`)**: Places `tailscale` on your Homebrew `PATH` (`/opt/homebrew/bin` on Apple Silicon or `/usr/local/bin` on Intel). Because Homebrew runs `tailscaled` as root, run `sudo tailscale set --operator=$USER` if `stampede install` reports permission denied for `tailscale serve`. Do not run Homebrew's `tailscaled` alongside the Tailscale GUI app.

Once `tailscale` is on `PATH` and MagicDNS and HTTPS Certificates are enabled for your tailnet, rerun `stampede install` to serve Stampede at `https://<machine>.<tailnet>.ts.net:8443`.

## Updates and restarts

Self-updating works the same as on Linux: **Settings → General** (or `stampede update`) downloads the newest Release, verifies its Ed25519 signature, restarts the LaunchAgent, and automatically restores `stampede.previous` if the new Release fails to start.

The LaunchAgent sets `AbandonProcessGroup` to `true` (analogous to `KillMode=process` on Linux) so running Terminals and Chats stay alive across restarts and Updates.

## Differences from Linux

- **Login session and sleep**: The LaunchAgent uses `RunAtLoad = true`, so Stampede starts when you log in to macOS rather than before login after a reboot (macOS has no equivalent of Linux `loginctl enable-linger`). Putting the Mac to sleep pauses the Host and disconnects Devices; adjust macOS sleep settings or use `caffeinate` if you want the Host to stay reachable while unattended.
- **File watching**: Uses macOS FSEvents instead of Linux `inotify`.
- **Fonts**: Discovers `.ttf` and `.otf` font files in `~/Library/Fonts`, `/Library/Fonts`, `/System/Library/Fonts`, `$XDG_DATA_HOME/fonts` (`~/.local/share/fonts`), and `~/.fonts`. Hidden system fonts and `.ttc` collections are skipped.
- **Language servers**: Pinned downloads for TypeScript, Node, `ty`, and `ruff` are built for both `macos-arm64` and `macos-x64`.
- **Cloud Hosts**: A macOS Home Host can create and manage Linux Cloud Hosts normally.
- **Orphaned background processes**: macOS has no Linux subreaper (`PR_SET_CHILD_SUBREAPER`), so double-forked processes reparented to PID 1 (`launchd`) are not automatically terminated when a Terminal closes; direct children and descendant trees are still terminated.
- **Claude Code login check**: On macOS, Claude Code stores OAuth credentials in the macOS Keychain by default rather than `~/.claude/.credentials.json`, so `stampede install` and `stampede status` may print a Claude Code login reminder even when you are already signed in.

## Building from source

`./setup` and `./rebuild` currently require Linux with `systemd`. To build and run Stampede from source on macOS, see [docs/development.md](development.md).
