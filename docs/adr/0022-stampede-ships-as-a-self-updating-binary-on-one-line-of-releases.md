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
- Stampede Work bundles the same binary ([ADR 0026](0026-stampede-work-is-an-edition-of-one-binary.md)) with a native tray. Opening the installed web app or Chrome keeps the browser engine consistent across platforms. Closing the window leaves the Host running.
- Rejected: a tray or desktop app to manage the service in Stampede itself, for the reasons in ADR 0001.
