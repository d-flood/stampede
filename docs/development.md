# Developing Stampede inside Stampede

## New machine

The development and rebuild workflow still needs Linux with a systemd user session, a C compiler, `git`, `curl`, `xz`, and Python 3.9+ (`./setup` prints the install command if any are missing).

```sh
git clone https://github.com/d-flood/stampede.git
cd stampede
./setup
```

`./setup` installs missing toolchains without sudo: Rust via rustup, Zig 0.17 in `~/.local/zig`, and Node with pnpm in `~/.local`. Tools already present at a suitable version are reused. When Tailscale is running with HTTPS certificates enabled, it serves Stampede at `https://<machine>.<tailnet>.ts.net:8443`. It then builds Stampede, installs it as a systemd user service and starts it at http://127.0.0.1:4580 via `./rebuild`, and prints the remaining sudo commands (base packages, lingering, Tailscale operator) and agent logins. Rerun `./setup` after those steps; it accepts the same options as `./rebuild`. `./setup --toolchain` installs only the toolchains and stops, needing no systemd session; CI uses it.

On macOS, `./setup` and `./rebuild` are not yet supported (they require Linux `systemd`), but building and running from source works directly once Rust (stable), Zig 0.17, Node 24, and `pnpm` are installed:

```sh
./serve --dev --port 4581
```

Or build a release binary with `./serve` (or `pnpm -C web install --frozen-lockfile && pnpm -C web build && cargo build --release`).

A source-built Host never self-updates; update it from a checkout with `git pull && ./rebuild` on Linux (or rebuild from your checkout on macOS).

Develop Windows code on Linux too; the setup and rebuild scripts do not run natively on Windows.

## Rebuilding

Use a debug binary for the local development loop:

```sh
./serve --dev --port 4581
```

This reuses frontend dependencies and output while unchanged, builds Rust in debug mode, and runs in the foreground. It shares Cargo dependency artifacts across the repository's worktrees; switching checkouts invalidates Stampede's own compilation so binaries and tests use the correct sources and asset directory. Debug builds read frontend assets from disk, so rebuilding the frontend does not recompile Rust. Restart the development Host after Rust changes.

Use `./rebuild` to deploy the release binary to the systemd service. It needs Linux with a systemd user manager, Python 3.9+, Rust, and pnpm. Stop any manually launched `./serve` on the service's port once before switching.

```sh
./rebuild
```

The first run installs and enables `stampede.service`, enables lingering, and starts the server at http://127.0.0.1:4580. Agent commands inherit the installing shell's PATH. To configure Tailscale Serve too:

```sh
./rebuild --https-port 8443
```

`--port`, `--data-dir`, and `--config` accept the same values as `serve`. Later runs remember the service settings; `--local-only` skips Tailscale setup without removing existing Tailscale routes.

Every run locks deployment, builds the frontend and Rust while the old server stays available, atomically replaces `~/.local/lib/stampede/stampede`, and restarts the user service. It waits up to 30 seconds for `/api/version` to report the new build ID. Startup failure restores the previous binary and service configuration and restarts it. Build failure leaves the running server untouched. This does not undo data migrations or project edits.

Terminal holders, Claude holders, and the Codex daemon survive the service restart. The browser reconnects and offers Reload when its build differs; save dirty editors before reloading. Authorize the complete `./rebuild` command before the restart so recovery cannot get stuck awaiting an approval through the unavailable server. The agent also needs access to the user systemd bus and installation directory.

```sh
systemctl --user status stampede
journalctl --user -u stampede -f
```

The last binary is retained at `~/.local/lib/stampede/stampede.previous`. To recover manually, copy it to a temporary sibling, rename that over `stampede`, then run `systemctl --user restart stampede`.

Deployment checks: `./check runner`. Browser and agent recovery checks: `./check e2e rebuild.spec.ts` and `./check rust --test integration terminal_survives_restart::` (also `chat_claude_restart::` and `chat_codex_restart::`).


## Checks

```sh
./check
./check rust --test integration files::
./check e2e editor.spec.ts
./check components text.test.ts
./check runner
./check perf
./check all
./check prune
```

`./check` runs frontend type checks, Vitest unit/component tests, functional Rust tests, deployment tests, desktop browser tests, and type-checks the Windows target (`./check windows` runs that check alone). The reusable Windows workflow runs the native Rust tests and desktop browser suite on pushes to `ci/windows/**` branches and as part of Checks on `main`. `./check perf` runs Rust stress/memory checks and browser timing and memory budgets, serially, on an otherwise idle machine. `./check all` runs both suites and adds the phone browser tests. Rust performance cases are marked ignored in the functional suite; they remain part of the complete check.

For interaction timings, run `./check perf` and read `target/check/e2e-perf.log`. The large Project case opens Files, expands five directories of 300 files each, opens Terminal and Chat tabs, and measures Send until the first user message appears with Fake Claude. The 500-turn Chat case times the latest reply from opening a Session, reloading with the Chat visible, and selecting its Tab after reloading on a Terminal. The separate Chat paint time starts when the transcript reaches the browser. The Jump to latest case enables normal motion and measures five jumps from the top of the Chat.

`./check components` runs browser component tests without a Rust build or a production frontend build. It uses Vitest Browser Mode to mount production Svelte components with their styles and fonts, alongside ordinary Node unit tests. These tests also run with the default check. Filter by filename or use `--project unit`, `--project desktop-components`, or `--project pixel-components`. Keep rendering, formatting, and isolated interaction cases here; reserve Playwright E2E for Host/provider wiring, persistence, and navigation. Browser suites request reduced motion and assert settled behaviour rather than animation timing or frame counts.

`./check runner` runs the Python check-runner, build-storage, and deployment tests without frontend dependencies or Rust compilation.

An overlapping check in the same repository, including another worktree, exits immediately. Interrupting a check stops its children and detached test processes. Each E2E test has its own Host, temporary data, and port, cleaned up immediately after the test; its fixture repositories are copied from a template prepared once per worker. Vitest allocates its own free local ports. `./check e2e` and `./check all` run browser tests on both the desktop and phone projects unless tagged `@desktop` or `@phone`; a plain `./check` runs only the desktop project, while Vitest component tests still cover both form factors. Tag tests whose behaviour doesn't depend on the form factor so they run once.

Frontend dependencies and builds are reused while their content is unchanged. Additions, deletions, configuration/version changes, and missing or modified build output invalidate the frontend build. Each stage reports elapsed time separately, including Rust compilation and test execution. Logs are replaced on each run in `target/check/`; failures print the log tail. Rust integration tests compile into one `integration` test binary; filter by file with its module path, such as `files::`. E2E uses the same development binary as Rust tests, with line tables for Stampede and no debug information for dependencies. Release builds remain part of `./rebuild` and continue to embed frontend assets.

Run `./check prune` for cache maintenance. It removes abandoned temporary build directories and build artifacts that no build has read for a week, skipping a profile while Cargo is building it. Builds and ordinary checks do not scan or prune the build cache at startup.

Defaults leave room for the desktop: four Cargo jobs, four Rust test threads, two Tokio workers per runtime, and three Playwright workers, balancing individual isolated tests across files. Override with `CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`, `TOKIO_WORKER_THREADS`, or Playwright's `--workers` argument. Vitest also defaults to three workers.

Browser tests require a real GPU. Install full Chromium with `pnpm -C web exec playwright install chromium --no-shell`, and run checks with GPU access outside the agent sandbox. The [Chromium channel](https://playwright.dev/docs/browsers#chromium-new-headless-mode) uses full headless Chrome; Linux uses the [Vulkan ANGLE backend](https://chromium.googlesource.com/chromium/src/+/HEAD/docs/gpu/using-gpu-hardware-in-headless-chrome.md) without requiring `DISPLAY`. SwiftShader fallback is disabled, and hardware compositing, rasterization, and WebGL are checked before and after each Playwright worker or Vitest browser test file. Software rendering fails the check. CI runners use `STAMPEDE_SOFTWARE_RENDERING=1` to disable GPU checks and browser performance budgets. Don't set it locally.

Checks runs Rust tests on Linux x86_64 and aarch64 and splits Windows Rust tests across two runners. Linux x86_64 and Windows each run two desktop browser shards. One Linux browser shard runs the component suite. A separate macOS workflow runs Rust tests on Intel and Apple silicon. To reproduce the Linux Rust suite with cargo-nextest 0.9.152 installed, run `./check nextest -- --workspace --locked` after building the frontend. CI retries failures once for diagnosis. A pass on retry still fails the job and appears in the stability summary.

## Compute acceptance

Exercise Compute by hand only in a disposable Host and Project, never on an active Epic or an SSH account the user hasn't approved for it.

1. Build `stampede` and copy the binary aside. Start it with `serve --port 0` and its own `--data-dir` and `--config`. Set `update_check = false`, `auto_fetch = false`, a Rig, and `STAMPEDE_RELEASES_URL=http://127.0.0.1:9/`. To simulate a computer on this Host, put `crates/stampede/tests/fake/ssh` first on the Host's `PATH` as `ssh` and set `STAMPEDE_TEST_ROOT`. Link the toolchains it needs, such as `~/.cargo`, `~/.rustup`, the pnpm store and `~/.cache/ms-playwright`, into `$STAMPEDE_TEST_ROOT/ssh/<alias>/home`.
2. Clone this repository and add four linked worktrees with distinct committed and uncommitted changes. Break one Ticket's check on purpose.
3. Open each worktree as a Project, create a Chat in each, allow the clone in **Settings → Compute**, and set **Jobs at a time**.
4. From each Chat, call `run_compute` with `stampede chat-tools --data-dir <dir> --chat-id <chat>`. Use `./check e2e worktrees.spec.ts --project=desktop -g 'a Project at a repository root'` as the command and `["web/test-results"]` as `outputs`. Read queue and run times from `compute-jobs.json`.
5. Run one local slot, then one local slot plus one computer. Run four slots only across computers that can each take a full check without slowing the others. Open the broken Ticket's returned screenshot and log from its own results folder. Then merge the branches locally.
6. Stop the Host and delete its data folder. A computer's caches are under `~/.cache/stampede-compute-cache`.

Each job's copy has no `.git`, so the copy's own `target/check/run.lock` serializes checks inside it, and Compute's slot limit spaces them out. `CARGO_TARGET_DIR` points at the slot's build cache. Compute never sets `STAMPEDE_CHECK_LOCKED`.
