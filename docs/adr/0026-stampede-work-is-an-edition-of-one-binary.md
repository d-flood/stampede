# Stampede Work is an Edition of the one Stampede binary

Stampede Work is the same binary and web client as Stampede with fewer features, not a second server built on a shared core.

- Work is a strict subset: every feature it has, Stampede has too, so one glossary covers both.
- A Host reports its Edition's features and registers nothing for the rest.
- The Edition is a Host setting; the installer only picks its default.
- The developer features bring no heavy dependency, so a separate binary would save little.
- Remote access means one client must work against any Host.
- Rejected: a shared core crate with separate servers, because the split falls across `enum Control` in `device.rs` and `+page.svelte`, and adds a second release pipeline.
