# Stampede Work desktop app

GitHub Releases include the macOS DMG and Windows NSIS installers, and
`install-work.sh` and `install-work.ps1` for command-line installation.

Settings → General checks the signed Release manifest. The desktop updater verifies the
package signature, version and SHA-256 before installing the macOS app archive or Windows
NSIS installer. Work restarts its bundled Host and leaves an independently running Host
alone. The window connects to loopback only. Open a remote Host's HTTPS address in a browser.

Build locally on macOS or Windows with the Tauri 2 CLI and its platform prerequisites
(see [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/)).
The desktop shell is independent of Stampede's Cargo workspace.

Build Stampede for the intended target, including its web client, then copy
that executable into `app/binaries/` named `stampede-<target-triple>` (with
`.exe` on Windows). The sidecar must be from the same source revision as the app.

For example, from the repository root on Apple Silicon:

```sh
pnpm -C web install --frozen-lockfile
pnpm -C web build
cargo build --release --target aarch64-apple-darwin
mkdir -p app/binaries
cp target/aarch64-apple-darwin/release/stampede app/binaries/stampede-aarch64-apple-darwin
cd app
cargo tauri build --target aarch64-apple-darwin
```

On Windows x64 (PowerShell):

```powershell
pnpm -C web install --frozen-lockfile
pnpm -C web build
cargo build --release --target x86_64-pc-windows-msvc
New-Item -ItemType Directory -Force app/binaries
Copy-Item target/x86_64-pc-windows-msvc/release/stampede.exe app/binaries/stampede-x86_64-pc-windows-msvc.exe
python scripts/conpty.py app/binaries
Copy-Item licenses/ConPTY.txt app/binaries/ConPTY-LICENSE.txt
Set-Location app
cargo tauri build --target x86_64-pc-windows-msvc
```

If Cargo uses a custom target directory, copy the sidecar from there instead.
The output is a macOS DMG containing an ad hoc-signed app or an unsigned Windows NSIS installer.
Install the bundle to exercise native notifications. Release builds use
`scripts/release_build.py out --work` and `scripts/release_work.py out` with the Tauri CLI.

See the Desktop app section of `docs/manual-checklist.md` for verification.
