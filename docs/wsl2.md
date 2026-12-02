# Running Stampede in WSL2

These steps have not been verified on a Windows computer yet.

Use a WSL2 Host for Linux Projects on a Windows computer, opened from a browser on Windows. For Projects on local Windows drives or needing Windows toolchains, see the [native Windows Host](windows.md). Both Hosts can run side by side.

## Prerequisites

- WSL2 with systemd support (WSL 0.67.6 or newer; check with `wsl --version` and update with `wsl --update` in PowerShell or Command Prompt).
- A Linux distribution on `x86_64` or `aarch64` with `glibc` 2.28 or later, `curl`, `tar`, and `sha256sum`.

## 1. Enable systemd in WSL2

Inside your WSL2 Linux distribution, create or edit `/etc/wsl.conf` (for example with `sudo nano /etc/wsl.conf`) and add:

```ini
[boot]
systemd=true
```

From PowerShell or Command Prompt on Windows, shut down WSL so the change takes effect:

```powershell
wsl --shutdown
```

To stop only one distribution instead of all running distributions, run `wsl --terminate <DistributionName>`.

Reopen your Linux distribution and confirm systemd is running:

```sh
systemctl list-unit-files --type=service
```

## 2. Install Stampede

Inside your WSL2 Linux distribution, run the installer:

```sh
curl -fsSL https://github.com/d-flood/stampede/releases/latest/download/install.sh | sh
```

The installer checks your environment, installs Stampede under `~/.local/lib/stampede` without `sudo`, registers and starts the `stampede` systemd user service, and prints the local address along with any missing parts of the Toolkit (such as Agent CLIs or `gh`).

## 3. Open Stampede from Windows

Open the local address printed by the installer (by default `http://127.0.0.1:4580`) in a browser on Windows. WSL2 forwards loopback ports from the Linux distribution to Windows.

Manage the service from inside WSL2 with `stampede start`, `stampede stop`, `stampede status`, `stampede update`, and `stampede uninstall`.
