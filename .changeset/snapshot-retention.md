---
bump: patch
---

Stampede now cleans up Snapshot history older than 30 days even for closed Projects. Older history can expire sooner to fit the shared 8 GiB budget, adjustable with `storage.snapshot_history_max_mib`.
