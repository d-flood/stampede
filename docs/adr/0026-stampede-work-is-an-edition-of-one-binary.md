# Stampede Work is an Edition of the one Stampede binary

Stampede Work uses the same binary and web client as Stampede, with different onboarding and defaults rather than different capabilities.

- A user need not understand Terminals to get started or switch Editions to open one later.
- Features that need a repository (git, Epics, PR reviews, Cloud Hosts) follow the Project, not the Edition: a repository Project shows them on any Host, and a plain folder never does.
- The Edition shapes how developer tools are presented, not whether a Host permits them. The Edition applies without a restart.
- The Edition is a Host setting; the installer only picks its default. Explicit launcher choices belong to the Device and survive Edition changes.
- The developer features bring no heavy dependency, so a separate binary would save little.
- Remote access means one client must work against any Host.
- Rejected: a shared core crate with separate servers, because the split falls across `enum Control` in `device.rs` and `+page.svelte`, and adds a second release pipeline.
