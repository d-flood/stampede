# Events are checked against their source

An Automation can wait for a Chat to need the user, a turn to finish, a Run to finish or a Ticket to merge. The Host's broadcasts only say that something may have changed. What a rule acts on is the source's own record: an Epic's log, read from the byte where the rule last stopped, and the last status each Chat announced, saved with the Chat.

- An event is known by where its source recorded it, together with the rule's revision. Hearing of it again, live or after a restart, starts nothing.
- A Chat saves only its last announcement. When a broadcast lagged, earlier ones are gone, so the rule records that it may have missed one instead of guessing.
- Events that wait together start one Occurrence for the latest. An event that comes while the rule's own call is under way starts nothing, because that call may have caused it. Ten calls set off by events within an hour hold the rule until the user resumes it.
- A rule hears only what happens after it was approved or resumed. Repeating schedules likewise start once for the latest time missed.
- A finished turn says nothing of whether its task is done, so the two are never shown as the same.
- Rejected: a durable queue of every event, because the sources already keep one; and polling Chats, because an idle rule should cost nothing.
