# Security Policy

## Reporting a vulnerability

Report security vulnerabilities privately through GitHub's [private vulnerability reporting](https://github.com/d-flood/stampede/security/advisories/new) on this repository (under the **Security** tab). Do not open a public issue.

## Supported Releases

Only the newest Release receives security fixes. Updates move forward only; apply the newest Release from **Settings** or by running `stampede update`.

## Scope and trust model

Stampede is built for one person on their own Host and Devices.

- **Single-user Host**: A Host binds to loopback (`127.0.0.1`) and does not authenticate local requests. Anyone with an OS account on the Host can reach Stampede, so a Host must be a single-user computer. Reports that rely on another local OS user accessing Stampede are out of scope.
- **Address and origin filtering (in scope)**: Requests are filtered by address rather than authenticated. A Host answers only requests whose `Host` header (and `Origin` header, when present) matches its loopback address, its Tailscale Serve address, or an address listed under `addresses` in config, and HTML responses send `Content-Security-Policy: frame-ancestors 'self'`. Bypasses of this check—such as a web page on another origin reaching the Host's API or WebSocket—are in scope.
- **Tailnet access control (in scope)**: Over Tailscale Serve, a Host answers only the Tailscale login that owns the Host's node plus any logins listed under `tailnet_users`. Bypasses of this login check are in scope.
- **Update verification (in scope)**: Release Updates verify Ed25519 signatures against compiled-in public keys before replacing the program. Bypasses of Release signature or checksum verification are in scope.
- **Agents**: Agents run with the permissions configured on their Rigs and Chats. Vulnerabilities in the Agent CLIs themselves should be reported to their respective maintainers.
