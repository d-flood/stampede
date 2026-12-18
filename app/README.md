# Stampede Work desktop launcher

The launcher installs the per-user Host on first use, then opens the web client
through the installed `stampede tray` command. An existing installation keeps
its Edition and port. The launcher exits immediately after handing off.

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
The second builds the launcher and packages them for distribution. The verifier
ships separately for the command-line installers. The macOS DMG and update
archive contain the same ad hoc-signed app. Windows uses a per-user NSIS
installer. The installed Host and tray share one executable and one signed
Release update. The tray runs separately from the service manager.

On Windows, `python scripts/release_work.py out --store store` also packs the
Microsoft Store package from `app/msix/` with the Windows SDK. Windows installs
it once signed. The Store controls updates. The Host and tray run from the
package and keep their own settings, data and loopback port in LocalState.
Windows Startup Apps controls sign-in for both. Uncheck Start tray at login
to start just the Host. Uninstalling removes package data, so back it up first.
See the
Microsoft Store section of `docs/releasing.md`.

See the desktop checklist in `docs/manual-checklist.md` for verification.
