# Project Chats follow Main across worktrees

Outside a Run, a Project Chat moves with Main on each confirmed worktree change within the same repository and Host, even mid-turn and into worktrees created outside Stampede.

- The Project rail and Project tools must agree with where the Agent is working.
- Each Project keeps its own Website access and Snapshot history.
- History uses the last verified worktree because the Agent's history may still name the original checkout.
- A command or Subagent working elsewhere does not establish that Main moved.
