# Stampede Work system tray

A native Rust tray starts the bundled Host and opens its loopback address in a
browser. It reuses a separate Host on port 4580 without taking ownership of it.
Closing the browser leaves the service running.

Use Rust, pnpm and the platform toolchain from the Release workflow. Windows
also needs NSIS 3. On macOS, run these commands from the repository root.

```sh
python3 scripts/release_build.py out --work
python3 scripts/release_work.py out
```

On Windows x64, use PowerShell.

```powershell
python scripts/release_build.py out --work
python scripts/release_work.py out
```

The first step builds the Host with the web client and the Release verifier.
The second builds the tray and packages them for distribution. The verifier
ships separately for the command-line installers. The macOS DMG and update
archive contain the same ad hoc-signed app. Windows uses a per-user NSIS
installer for both installation and updates.

Direct installs enable **Start at login** on the first bundled Host start.
The tray checks the signed Release manifest, package signature, version and
SHA-256. Local Settings requests travel over the bundled Host's standard
streams. When a separate Host is running, use the tray to update Work.

See the desktop checklist in `docs/manual-checklist.md` for verification.
