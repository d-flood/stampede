# Secrets stay in the operating system's protected storage

A secret the user enters for an MCP server is kept only in the Host's own protected storage: a Secret Service keyring on Linux, the login Keychain on macOS and Credential Manager on Windows. Stampede records its name and when it was saved.

- Records, logs, layouts and backups of Stampede's data then never hold a secret.
- Each is bound to one approved revision, so a changed server never inherits it. The accepted cost is entering it again after an update.
- It reaches that server alone, as an environment variable or a header, and is taken out of everything the server says.
- A Host without such storage, such as WSL or a headless server with no keyring, can't take secrets until the user sets one up there.
- As in ADR 0021, this doesn't keep a secret from other programs the same user runs.
- Rejected: an encrypted file of Stampede's own, because its key would lie beside it.
- Rejected: an unprotected fallback the user opts into, because Stampede couldn't then say where a secret is safe.
