# Stampede Work is an Edition of the one Stampede binary

Stampede Work is the same binary and web client as Stampede with fewer features, not a second server built on a shared core.

- Work is a strict subset: every feature it has, Stampede has too, so one glossary covers both.
- Features that need a repository (git, Epics, PR reviews, Cloud Hosts) follow the Project, not the Edition: a repository Project shows them on any Host, and a plain folder never does.
- The Edition decides only the developer tools that belong to a Host (Terminals on offer, language servers, the dev-server Browser) and how Stampede is installed; a Host refuses tools its current Edition leaves out. The Edition applies without a restart.
- The Edition is a Host setting; the installer only picks its default.
- The developer features bring no heavy dependency, so a separate binary would save little.
- Remote access means one client must work against any Host.
- Rejected: a shared core crate with separate servers, because the split falls across `enum Control` in `device.rs` and `+page.svelte`, and adds a second release pipeline.
