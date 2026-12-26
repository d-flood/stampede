# Home is the only Assistant on a Host

Home keeps its identity across Projects and Sessions, and Project Chats can direct work in their own repository.

- A separate Assistant for every Project would duplicate the organization Projects already provide.
- General keeps one history while Stampede starts fresh Sessions with short summaries. This bounds the context a new message can bring back after cache expiry and preserves continuity when changing Rigs.
- A summary is conversation history. Learning a memory follows the separate controls in [ADR 0032](0032-learned-memory-is-independent-of-session-history.md).
- Named Threads keep their own Rigs. Changing Home’s default affects General and the initial choice for new Threads.
- A Linked Chat remains an independent Project Chat under [ADR 0030](0030-project-chats-follow-main-across-worktrees.md). Chats that start more work share their original caller’s limit.
