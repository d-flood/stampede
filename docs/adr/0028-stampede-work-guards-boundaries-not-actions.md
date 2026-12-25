# Stampede Work guards boundaries, not actions

Stampede Work normally asks where an Agent may act, but an Agent may stage an editable command for the user to run in a Terminal.

- Work should not assume every user can judge a shell command or that none can.
- Staging a command does not execute it or authorize it to run unattended.
- Stampede can approve an edit in a plain Project only when every target still matches a verified copy in the turn's Snapshot.
- Commands are judged by the Agent's own automatic mode; an Agent without one asks the user for every command.
- Website access is granted per Project, to read or to act, and a website with no grant is blocked.
- Agents are told to ask before submitting, paying or sending. This is advisory: Stampede can't tell that a click submits.
- Accepted cost: Website access limits where an Agent acts, not what it does on a granted website.
- Rejected: model-written explanations of each command, because they cost tokens and can be wrong.
