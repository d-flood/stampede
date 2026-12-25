# Each window directs one Host; Cloud Hosts are retired

A Stampede window connects to one Host and lists only that Host's Projects, Chats, accounts and Release. Stampede no longer creates, reaches or mirrors Cloud Hosts.

- Supersedes ADRs 0017, 0018 and 0019. Moving a whole worktree, its Agent logins and its branch onto another installation was too much work just to run a heavy command elsewhere.
- A Device opens one connection to its Host. Project IDs carry no Host, and no route proxies to another Stampede.
- What earlier Releases recorded about Cloud Hosts stays readable without contacting Fly.io, so a returning user can rescue remote work. Ended Sessions keep their cloud reason (ADR 0020).
- A stale request for a Cloud Host is refused rather than quietly served locally.
- Users with several Hosts open one window per Host; a window never directs two.
- Rejected: keeping a dormant Cloud Host provider for later, because remote work will submit commands from a Chat without moving it.
