# A sign-out needs proof of its warning

A warning followed by a sign-out is one Occurrence whose steps each wait for proof of the last. An MCP server gives that proof as structured data: which sign-in it found, when the warning was displayed to it and when it was signed out.

- A sign-in is known by an ID the server never reuses, not by a user name. The sign-out must accept that ID, so a new sign-in with the same name can't be signed out by mistake.
- A queued warning is not a displayed one. Without proof the sign-out is dropped and the user chooses a warning alone, a new approval or doing it themselves.
- The five minutes start when the Host receives the proof, because another computer's clock could shorten them.
- An Occurrence that hasn't signed anyone out 20 minutes after its planned warning never will. A warning displayed too late for the full wait ends it at once.
- Extending makes a new revision with a new warning. An old warning never counts toward a new sign-out.
- After a lost answer the Host never sends the request again. It accepts a receipt only if it matches the ID the Host saved and sent with that specific call. Two warnings for the same sign-in can have overlapping time windows.
- Rejected: two linked Automations, because one could be extended or cancelled without the other.
