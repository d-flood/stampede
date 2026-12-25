# Automations have portable logic and explicit Host dependencies

Stampede embeds Monty for short Python steps while the Host owns waits, approvals and execution records.

- Custom logic must work on a fresh Host without installing Python or Node.
- Users can still choose approved Host programs and integrations when they need packages or capabilities outside Monty's Python subset.
- An unsupported operation must not silently switch a step to an unrestricted Host program.
- Packaging and fault isolation still need verification.
