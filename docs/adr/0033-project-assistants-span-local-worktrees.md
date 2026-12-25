# Project assistants span local worktrees, but Threads keep a target

A repository's local worktrees share one Project assistant, while each of its Threads keeps an explicit target Project.

- Decisions made in one checkout matter in others.
- Switching the Focused Project on a Device must not silently redirect work.
- A Linked Chat still follows Main under [ADR 0030](0030-project-chats-follow-main-across-worktrees.md).
