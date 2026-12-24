# The Host owns Automations

An Automation belongs to the Host, not to the Agent or Chat that created it.

- Closing a Chat or switching providers must not stop scheduled work.
- An Automation can act without an Agent.
- Rejected: relying on an Agent's scheduler, because its lifetime need not match the Automation's.
