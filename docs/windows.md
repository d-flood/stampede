# Running Stampede on Windows

The native Windows Host is experimental. Use it for Projects on local Windows drives or needing Windows toolchains. Use a [WSL2 Host](wsl2.md) for Linux Projects.

## Requirements

- Windows 11 x64 and [Git for Windows](https://gitforwindows.org/).
- Optional PowerShell 7; Stampede defaults to it when installed, otherwise Windows PowerShell 5.1.
- Optional Toolkit programs: the Agent CLIs (Claude Code, Codex, GitHub Copilot and Google Antigravity), `gh` for GitHub pull requests, and [Tailscale](https://tailscale.com/download/windows) to reach the Host from other Devices.

Install and sign in to the Agent CLIs you use. The installer reports missing or logged-out Toolkit programs. Stampede does not ask for a sign-in; use it on a single-user Host.

## Install

From PowerShell, without administrator rights, once Windows Releases are published:

```powershell
irm https://github.com/d-flood/stampede/releases/latest/download/install.ps1 | iex
```

The installer downloads the latest Windows Release over HTTPS, checks its SHA-256 checksum, installs for the current user, and registers and starts a Scheduled Task. It adds the Stampede CLI directory to the user's PATH and prints the local address (normally `http://127.0.0.1:4580`) and the tailnet address when available.

For a pre-Release candidate, see the [manual checklist](manual-checklist.md#8-windows-host). Windows Releases are signed by Stampede's Release key, not with Authenticode; Updates verify the Release signature.

## File locations

| Purpose | Path |
| --- | --- |
| Configuration | `%APPDATA%\stampede\config.toml` |
| Data | `%LOCALAPPDATA%\stampede` |
| Installed programs (one folder per Release) | `%LOCALAPPDATA%\stampede\program` |
| CLI | `%LOCALAPPDATA%\stampede\bin\stampede.cmd` |
| Custom Ghostty themes | `%USERPROFILE%\.config\ghostty\themes` |

## Managing the Host

Run these commands from PowerShell:

```powershell
stampede start
stampede stop
stampede status
stampede open
stampede update
```

The per-user Scheduled Task (`stampede-<user SID>`) runs at login and restarts on failure. After a reboot the Host cannot serve Devices until you log in. Locking Windows does not end the Host; sleep suspends it. Rebooting or logging out ends running Terminals; they come back as Ended Terminals with their last output. Stopping, starting or Updating Stampede while logged in keeps Terminals alive.

Apply Updates from **Settings → General** or `stampede update`. If the new Release fails to start, Stampede restores the previous one.

Remove the login task, installed programs and Tailscale Serve route with `stampede uninstall`. To remove the data and configuration too, use `stampede uninstall --purge`.

## Projects, Terminals and other Devices

- Open Projects on local drives only, not network shares or `\\wsl.localhost`. Run a [WSL2 Host](wsl2.md) beside the Windows Host for Linux Projects.
- Terminals run PowerShell by default. To select a different shell, set the top-level `shell` array in `config.toml`, for example `shell = ["cmd.exe"]`. Setup Commands and Stampede's own commands use the configured shell on Windows.
- Stampede enables Git's long-path support. The Toolkit report warns if the Windows `LongPathsEnabled` setting is off. An administrator can enable **Enable Win32 long paths** in Group Policy under Computer Configuration → Administrative Templates → System → Filesystem, or set the `LongPathsEnabled` DWORD to 1 under `HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\FileSystem`. Stampede does not change that setting.
- With Tailscale running and MagicDNS and HTTPS Certificates enabled, Stampede configures Tailscale Serve. Open the printed tailnet address on another Device, including a phone.
- When a WSL2 Host already uses the default local or HTTPS port, the Windows installer picks the next free port and prints the address. Give each Host a distinct Host name in Settings.

## Limitations

- Cloud Hosts, Desktop and language servers are not supported yet.
- Codex Chats end when Stampede stops; resume them from their Session. Claude Code Chats survive Stampede restarts.
- Automatic storage maintenance is not supported yet.
- The Host runs only while the user is logged in, not before login after a reboot.
- The installer supports Windows 11 x64 only; developing Stampede still needs Linux.
