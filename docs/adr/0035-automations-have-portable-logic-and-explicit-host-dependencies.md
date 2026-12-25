# Automations have portable logic and explicit Host dependencies

Stampede embeds Monty for short Python steps while the Host owns waits, approvals and execution records.

- Custom logic must work on a fresh Host without installing Python or Node.
- Users can still choose approved Host programs and integrations when they need packages or capabilities outside Monty's Python subset.
- An unsupported operation must not silently switch a step to an unrestricted Host program.
- Each evaluation gets its own short-lived process of the Stampede binary, since a Monty stack overflow or refused allocation ends the process it happens in. Monty's own process pool would add a second binary and a gRPC stack.
- Monty enforces its memory limit only where the embedder counts allocations and has no limit on compile time, so Stampede's allocator counts and caps them and the Host keeps its own deadlines.
- Every Release build evaluates logic in the program it is about to publish, with an empty environment.
