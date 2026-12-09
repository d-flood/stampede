# Snapshots are copies Stampede keeps outside the Project, not a git history

Stampede records a Project's files before and after each Agent turn as plain copies in its own storage.

- Stampede records, never the Agent: an instruction to commit is advisory, uneven across Agents, and misses changes made by scripts.
- Copies live outside the Project, so nothing is added to a folder shared through Dropbox or OneDrive, and a repository the user already has is never touched.
- It generalises how Canvas versions are kept (`canvas.rs`).
- Accepted cost: protecting a file means holding a second copy, so large files are capped and the user is told.
- Rejected: git, because Stampede Work's users don't have it installed, expiring old history is awkward, Office files gain nothing from it, and recording reads every online-only file.
- Rejected: telling Agents to commit often.
