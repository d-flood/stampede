# Learned memory is independent of Session history

Stampede keeps what an Assistant has learned separately from the Sessions it learned from and the indexes used to find it.

- Changing how Stampede searches must not erase what an Assistant has learned.
- Search indexes are disposable, as they are for Sessions in [ADR 0020](0020-session-search-is-a-disposable-sqlite-index.md).
