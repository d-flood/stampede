# Stampede ships as a self-updating binary on one line of Releases

A one-line script installs Stampede as a user service on Linux, macOS and Windows, and one click in the web client takes an Update to the newest Release.

- Once running, the whole app is managed from the web client, so starting, stopping and Updating need only the CLI and Settings.
- Releases are cut by hand when a feature will stick, and often, because the Agent CLIs change underneath Stampede.
- Release artifacts are signed and Stampede verifies them, in place of operating-system code signing.
- Windows is native for Projects that live on Windows or need its toolchains; WSL2 stays for Linux Projects, and both Hosts can run on one computer.
- On Windows the Host runs from login, not from boot: installing needs no administrator or stored password, and it runs in the user's session with their Agent logins and PATH.
- Rejected: a Windows Service or a task that runs while logged out, because they need an administrator or a stored password and run outside the user's session.
- Rejected: stable and nightly channels, or following main, in favour of a single semver line versioned by changesets.
- Rejected: npm, PyPI and other package routes, because each adds a second way to update.
- The Microsoft Store package uses Windows startup registration and Store updates. The Host and tray run from the current package so upgrades leave no scheduled task pointing at an old version.
- Both Editions use one installed service and an optional tray process from the same executable. The service manager keeps the Host independent of the tray, and a single verified Update covers both. The desktop launcher defaults a fresh Host to Work ([ADR 0026](0026-stampede-work-is-an-edition-of-one-binary.md)).
