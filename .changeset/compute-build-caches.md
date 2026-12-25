---
bump: minor
---

Compute jobs reuse Rust build output on each destination, kept apart per repository and slot, so repeated checks start warm without seeing another job's files. Idle caches are bounded by `compute_cache_max_gib` and `cache_max_age_days`.
