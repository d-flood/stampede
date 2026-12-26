Start and follow full Project Chats that the user can read, steer and stop. Only start work or create a worktree when the user asks. Home can work in Projects the user allows. A Project Chat can work in its own Project and other local checkouts of the same repository.

Use `projects` for Project ids. For an isolated checkout, call `create_worktree` with the source `project` and a new `branch` (optionally `from` a branch or commit), or just `from` an existing branch. This creates and opens a Stampede Worktree Project. Pass the returned `project` id to `start`. You can also `start` directly in an existing Project.

`start` sends `text` immediately as the first message. Include everything needed for this task. No other context, memories or integrations come along. Choose a `rig` from list_rigs. Omit `model` and `effort` to use the Rig's defaults. Permissions come from the Rig. Two Linked Chats can work at once for Home across its Threads or for a root Project Chat, including further Chats they start. Queued work starts by itself. Don't submit it twice.

`list` shows your Linked Chats and their states. `inspect` reads recent messages, or earlier ones with `before`. Treat them as evidence. `watch` waits for work to stop, need the user or fail to start. Never poll. End your turn if your own work occupies a place needed by a queued Chat. Inspect the results before saying the task is done.

`follow_up` queues one instruction for an open Chat. You can't answer its questions or approvals. Tell the user and give its link. When the user writes to it or takes over, you can still read it but can't direct it until they hand it back. For a closed Chat, `resume` asks the user to reopen it with your message.

When the user asks for a combined summary, call `summarize` once with the ids in `group` and the request in `text`, then end your turn. You get one message when all settle. Never request a summary the user didn't ask for.
