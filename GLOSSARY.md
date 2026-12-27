# Stampede

A self-hosted workbench for directing AI Agents on code and on documents, served from the user's own computer and used from a browser or desktop app on any computer or phone.

## Language

### Structure

**Host**:
An operating system on a development computer that runs Stampede, its Projects, and their Terminals; Windows and a Linux distribution inside it are two Hosts on one computer.
_Avoid_: server, box, machine, computer

**Cloud Host**:
A retired kind of Host that earlier Releases created at Fly.io for one worktree; Settings keeps what they recorded so its work can be rescued.
_Avoid_: sprite, remote host, sandbox, VM

**Toolkit**:
The programs a Host needs for Stampede to work: Stampede itself and the Agent CLIs, plus gh where a Project is a repository.
_Avoid_: tools, dependencies, toolchain, requirements, prerequisites

**Host name**:
The name a Host goes by wherever it identifies itself, such as its installed app, so that several Hosts can be told apart; "Stampede" unless set.
_Avoid_: hostname, server name, alias, label

**Device**:
A single browser window connected to Stampede, with its own layout and Focused Project; two windows on one computer are two Devices.
_Avoid_: client, session, browser

**Desktop**:
A remembered graphical environment for one OS-user login on the Host or a paired computer, independent of the Device showing Stampede. Its identity survives logout and reboot; separate OS-user logins have separate Desktops.
_Avoid_: Device, Computer, control target

**Desktop pairing**:
A remembered trust relationship between a Desktop and a Host, separate from any Chat's Desktop access. A Desktop can have pairings with several Hosts, each independently revocable.
_Avoid_: Device pairing, Chat pairing

**Desktop access**:
The user's authorization for one Chat to use its selected Desktop, covering all applications until revoked or the Chat closes. Access does not override the Agent's approval rules or reserve the Desktop for that Chat.
_Avoid_: Rig permission, desktop ownership

**Desktop control**:
Exclusive use of a Desktop held by one authorized Chat for its current turn, including mid-turn waits. Control ends on completion or interruption without ending Desktop access.
_Avoid_: lease, lock, desktop access

**Website access**:
The user's authorization for the Chats of one Project to read, or to read and act on, a named website; a Drawer Chat is granted its own. A website with no grant is blocked.
_Avoid_: site allowlist, site permission, browser permission

**Compute**:
The Host service that runs a command an Agent deliberately submits with `run_compute` on a private copy of its Chat's worktree, including uncommitted changes, once the user turns it on for that repository. One Host-wide scheduler gives each job a slot on a destination it matches, this Host first, up to each destination's limit; the rest wait, with the reason shown in the Chat's Tray. Results return to the Chat; changes the command makes stay in the copy. Ordinary Agent shell commands and Terminals never use it.
_Avoid_: remote execution, job runner, sandbox

**Compute destination**:
Anywhere a Compute job runs: this Host (`local`) or a Compute computer. Each has a limit on jobs at a time and declared capabilities.
_Avoid_: target

**Compute computer**:
A computer the user connects for Compute by an existing OpenSSH alias, with a stable ID independent of its user-facing name, declared capabilities and an explicit readiness check. Adding or checking one never lets a repository use it; the user allows each repository, covering its linked and Ticket Worktrees but not other clones, and changing the alias or removing the computer withdraws that. An Agent reaches it by pinning a job to its ID, or automatically when this Host isn't allowed, lacks a required capability or has no free slot, and the computer matches the job's required capabilities and shell.
_Avoid_: remote, node, worker, Cloud Host

**Project**:
A directory on one Host, usually a git repository root, that owns its Terminals, open files, git view, and language servers; clones of one repository on two Hosts are two Projects. A git worktree is opened as its own Project.
_Avoid_: workspace, repo, folder

**Project location**:
A folder on a Host whose subfolders Open Project offers as Projects. The default is the home folder, except that Windows and Stampede Work prefer Documents when available locally.
_Avoid_: root, projects folder, search path

**Focused Project**:
The open Project a Device is showing. When it shows Home, all open Projects keep running in the background.
_Avoid_: active project, current project

**Worktree Project**:
A Project for a linked git worktree, nested under its repository's Project regardless of who created the worktree.
_Avoid_: child Project, branch Project

**Snapshot**:
A record of a Project's files as they were before or after an Agent's turn, from which any of them can be restored.
_Avoid_: version, checkpoint, backup, commit

**Terminal**:
A persistent shell belonging to a Project or to the Drawer that keeps running regardless of which Devices are connected or whether Stampede restarts.
_Avoid_: session, pty, pane

**Ended Terminal**:
A Terminal lost to a Host reboot, kept as a read-only record of its last output until dismissed.
_Avoid_: dead terminal, zombie

**Drawer**:
A slide-in panel over Home or any Project for one-off Chats and Terminals that belong to no Project. A one-off Chat can be moved to a Project.
_Avoid_: global chat, global terminal, quake terminal, scratch terminal

### Releases

**Release**:
A numbered, published build of Stampede; there is one line of Releases, each newer than the last.
_Avoid_: version, build, Landing, channel, nightly, stable

**Update**:
Replacing a Host's Stampede with a newer Release.
_Avoid_: upgrade, rebuild, reload

### Editions

**Edition**:
One of the ways Stampede is offered, with its own onboarding and defaults but the same capabilities. Features that need a git repository follow the Project, not the Edition.
_Avoid_: variant, version, flavor, mode

**Stampede Work**:
The Edition for knowledge work, with developer tools out of the way by default but available without switching Editions.
_Avoid_: work version, work variant, work mode

### Agents

**Agent**:
The underlying AI coding harness, such as Claude Code or Codex, driven by a Chat.
_Avoid_: assistant, bot, AI, harness

**Subagent**:
A child conversation that does a delegated piece of work for a Chat and reports back, spawned by the Chat's Agent or started by Stampede on another Rig at the Agent's request; it is not itself an Agent or a Chat.
_Avoid_: task, sidechain, helper, delegate

**Workflow**:
A script Claude Code runs in the background that starts many Subagents in named phases. In a Chat it is one Subagent whose page lists the Subagents it starts by phase.
_Avoid_: swarm, pipeline, orchestration

**Main**:
A Chat's own conversation, as distinct from those of its Subagents. Outside a Run, a Project Chat belongs to the Project for Main's confirmed worktree within the same repository and Host.
_Avoid_: parent, root, main session

**TUI**:
An Agent running its own terminal interface, started by the user in an ordinary Terminal. Stampede does not manage its lifecycle or status.
_Avoid_: agent, agent terminal

**Chat**:
An Agent that Stampede drives directly and shows in its own interface, belonging to a Project, a Home Thread or the Drawer. Once started, it keeps running when Devices disconnect or Stampede restarts and stops when its Tab is closed.
_Avoid_: conversation, thread, session, native agent

**Session**:
An Agent's own record of one conversation, kept in its native history whether a Chat or a TUI started it; a Chat drives one and can resume it after its Tab closes.
_Avoid_: past chat, conversation, thread, transcript, history

**Dormant**:
True of a Chat whose Agent has not started: it shows its Session's conversation, and its Agent starts when the user sends a message or forks it.
_Avoid_: preview, read-only, inactive, idle, asleep

**Ended Session**:
A Session whose native history is gone, such as when its Agent deleted it for age or its Cloud Host was retired, kept by Stampede as a read-only record until dismissed. It can be found, viewed and forked, but not resumed.
_Avoid_: archived session, orphaned session, dead session

**Fork**:
A new Chat that continues an earlier conversation from before one of its user messages, which waits in the new Chat's Composer, or from a Chat's latest finished turn, or from an Ended Session's end; the original is unchanged. Where the Agent cannot continue it natively, the new Chat receives the earlier messages as context.
_Avoid_: branch, clone, copy

**Handoff**:
A new Chat on any Rig that starts from a brief of an earlier Chat. The source Agent writes the brief as a Side question, and it waits in the new Chat's Composer. In a Thread, a Handoff instead begins the Thread's next Session, as its first message, once the user has reviewed it or written it themselves.
_Avoid_: transfer, summary, continuation

**Side question**:
A question asked in a Chat, even mid-turn, that its Agent answers without tools from the conversation so far, outside Main's history and the Session. Asked with `/btw`.
_Avoid_: btw, aside, side chat, ephemeral question

**Activity**:
An Agent's reads, searches, commands and edits between its messages in a turn, summarized in one line.
_Avoid_: tool calls, work log, steps

**Agent status**:
One of _working_, _waiting_ (blocked mid-task on the user, e.g. a permission prompt), or _done_ (finished its turn, with no Subagent still running, and sitting at its prompt).
_Avoid_: state, activity, idle

**Template**:
Instructions Stampede owns and sends as part of a prompt, such as a Ticket's first prompt, the Resolver's, or _/grill_ and _/create-epic_.
_Avoid_: skill, prompt file, command

**Clip**:
Text the user saves and reuses, inserted at the caret in any Composer by typing `;` and its name, and editable there before sending; unlike a Template, Stampede never expands or recognizes it.
_Avoid_: snippet, macro, canned prompt, saved prompt, skill

**Rig**:
A named configuration for a Chat — its Agent, model, effort, speed, Ultracode, permission mode and environment — started in a Project or the Drawer with one click or shortcut. Rigs also configure the Chats used by Runs.
_Avoid_: preset, profile, launcher

**Speed**:
How fast a provider serves a Chat's requests, usually at a higher cost. Each model lists its own choices; "standard" is the provider's normal speed.
_Avoid_: service tier, priority, fast mode

**Ultracode**:
A Claude Code setting, separate from effort, that lets Claude run Workflows on its own for substantive tasks.
_Avoid_: ultra effort

### Assistants

**Assistant**:
A persistent identity with its own instructions, memories, skills and tools, shared across its conversations even when its Rig changes. Turned off, it keeps all of these and does nothing until the user turns it on; what paused stays paused.
_Avoid_: Agent, bot, Rig

**Home**:
The personal Assistant shared across the Projects and Devices of one Host. Its tile comes first in the Project rail and its Threads open in the main window. Each Host has its own Home.
_Avoid_: global Agent, Home Host, Drawer Chat

**Excluded Project**:
A Project the user keeps Home from reading, along with its worktrees and any Projects inside it. Its own Chats and the user's History are unaffected, and what a Thread's Session already read can't be taken back.
_Avoid_: hidden Project, blocked Project

**Chat draft**:
A message Home suggests for a new Chat in a Project. The user can edit or cancel it; opening it puts it in that Chat's Composer, and nothing starts until the user sends it.
_Avoid_: Linked Chat, Handoff, task

**Integration proposal**:
A change to an Assistant's MCP servers, skills or reusable scripts, prepared by a Chat for the user to review at Home. Approval to install is distinct from making tools available or authorizing unattended actions.
_Avoid_: hook, installation command

**Skill**:
Instructions an Assistant reads when a task calls for them. It names every approved Skill to its Agent but gives the text only on request, and a Skill grants no permission.
_Avoid_: Template, Clip, script

**Script**:
One executable file kept for an Assistant, which only the user can run, in a Terminal, as the exact revision they approved.
_Avoid_: Automation, Skill, staged command

**MCP server**:
A local program or remote service that gives an Assistant tools. Approving one lets Stampede connect and list its tools. The Assistant may use only those the user turns on, and only for as long as their definitions stay the same. An update keeps the revision it replaces until it works, and a server turned off is neither used nor contacted.
_Avoid_: plugin, connector, extension

**Setup**:
Installing one program an MCP server needs and the Host lacks, started once for each approval, in a Terminal. Stampede never repeats it by itself; it only looks again for the program.
_Avoid_: dependency manager, Automation

**Secret**:
A value an MCP server can't work without, such as an API key, which the user enters for one approved revision of it. The Host keeps it in the operating system's protected storage and gives it to that server alone. Removing the server deletes it unless the user keeps it to delete later.
_Avoid_: credential in a Chat, setting

**Thread**:
One conversation with Home, kept when its Chat closes and able to span several Sessions. A named Thread starts on a Rig the user chooses and can continue on another with a Handoff or a clean start.
_Avoid_: Session, Subagent

**General**:
Home’s permanent Thread on its default Rig. When the Rig changes, Home carries a short summary or excerpts forward when available. Starting a clean Session keeps Home’s memories and the Thread’s history without carrying over the previous Session’s context.
_Avoid_: lead, master Thread

**Temporary Thread**:
A Thread that keeps the Assistant's personality and operating instructions but gets none of the user's preferences or memories and adds none. It is excluded from Assistant searches, not from History or the Agent's native history. A reminder or Linked Chat it suggests outlasts it only if the user reviews and keeps that exact text, with nothing that leads back to it.
_Avoid_: private Chat, incognito Session

**Linked Chat**:
A full Project Chat started by Home or another Project Chat. It follows Main independently and can keep working when the conversation that started it closes.
_Avoid_: child Agent, Subagent, Thread

**Takeover**:
The transfer of direction of a Linked Chat to the user, explicitly or with their first direct instruction. The conversation that started it can follow progress but cannot direct the Chat again until the user hands it back.
_Avoid_: Handoff, Fork

**Assistant identity**:
An Assistant's personality, the user's preferences and its operating instructions, each written or approved by the user and kept apart from its memories. It shapes how the Assistant works and grants no permission.
_Avoid_: system prompt, Rig settings

**Core memory**:
The small set of facts and preferences an Assistant brings to each non-temporary Thread.
_Avoid_: context window, history

**Long-term memory**:
What an Assistant has learned and can recall when relevant, distinct from the conversations it learned from. Its own guesses stay here, marked as such, until the user confirms them.
_Avoid_: Session history, transcript

**Recall by meaning**:
An option, off until the user turns it on, for Home to find memories that say something in other words, besides those that share words with a message. A small model on the Host does it, and turning it off removes the model without touching any memory.
_Avoid_: semantic search, embeddings, vector database

**Memory consolidation**:
An option, off until the user turns it on for an Assistant with a Rig and a limit of turns, to learn in the background from what they wrote in its Threads since. Each pass is one turn without tools, starts only for new messages and leaves anything the user settled for them to decide.
_Avoid_: training, heartbeat, dreaming

**Forgotten memory**:
A memory removed from an Assistant's knowledge and excluded from automatic recall and relearning from its known sources. Forgetting does not erase the original conversations from History.
_Avoid_: deleted Session, erased history

**Automation**:
A standing instruction for Stampede to act once or repeatedly at a given time or in response to an event, with or without an Agent. It outlives the Chat that created it.
_Avoid_: Run, Workflow, cron job

**Logic**:
Short Python in an Automation that decides, from what approved read-only tools answer and what it kept last time, whether to use other approved tools or tell the user something. Stampede evaluates it itself within fixed limits, and it can reach nothing on the Host.
_Avoid_: script, code step, sandbox

**Host program**:
A program already on the Host that an Automation runs outside those limits, with the user's own access, because they chose it. Its approval names the exact program, arguments, files and other programs it needs.
_Avoid_: script, command, shell step

**Analysis**:
A Report on what changed since the last one that reached the user, written in a new Chat that can only read what its Assistant may. An Automation starts it only when something did change, and what it covered counts as reported only once the Report is delivered.
_Avoid_: digest, heartbeat, summary job

**Occurrence**:
One time an Automation acted, or missed its time, on schedule, on an event or because the user ran it. It may stand for earlier times or events that started nothing of their own. Stampede records it before it acts and never repeats it, even when the outcome is uncertain. One whose approval no longer holds is blocked: it goes no further and says why.
_Avoid_: Run, execution, job

**Warning**:
An Automation's notice on the screen of one named person's sign-in, which may be followed by signing out that same sign-in. The sign-out waits five full minutes from when the Host has proof the Warning was displayed, and is dropped without that proof, after its expiry, or if the sign-in changed. Extending one drops the pending sign-out and starts over with a new Warning.
_Avoid_: notification, timer, countdown

**Report**:
What an Automation leaves in the Thread or Chat its user chose, shown there to the user and never sent to its Agent. Its delivery is recorded apart from what the Automation did, so a failed one can be retried alone.
_Avoid_: message, prompt, result

**Automation approval**:
The user's revocable authorization for one revision of an Automation to perform specific unattended actions on named targets, independent of a Chat's Desktop access. For a call to an MCP server it names the exact server revision, program, tool and arguments, and ends when any of them changes. For Logic it also names the Python, and for a Host program every file it pins. An Assistant needs separate approval for unattended use.
_Avoid_: Desktop access, Rig permission

### Pages

**Artifact**:
A folder with an index page in the Project's `.stampede/artifacts` folder, built by an Agent for the user to open and use rather than read, such as a quiz or a review table. Stampede serves it on its own origin, and it can save state. Its place there is all that makes it one; the Artifacts section lists them, and a plain folder's Files tree leaves `.stampede` out.
_Avoid_: page, app, deliverable, canvas, site

### Tickets

**Epic**:
A bounded body of work in one Project, made of a Brief and the Tickets that carry it out.
_Avoid_: milestone, feature, project

**Archived**:
True of an Epic hidden from every list without being destroyed.
_Avoid_: deleted, closed

**Brief**:
An Epic's governing document: the spec or map every Ticket's work answers to.
_Avoid_: spec, plan, description

**Ticket**:
One slice of an Epic, sized for a single Chat, naming the Tickets that block it.
_Avoid_: task, issue, story, card

**Ticket status**:
One of _not started_, _in progress_ (held by a Chat), _merging_ (complete and waiting for or undergoing its merge), _merged_, or _skipped_.
_Avoid_: state, stage, column

**Ticket tag**:
One of _Routine_ (predictable implementation), _Judgment_ (autonomous decisions), or _Frontend design_ (visual or interaction design). A Ticket can have none or several; tags describe its work without selecting a Rig.

**Ticket Rig**:
An optional saved Rig choice for a Ticket, overriding the Run's default when its Chat starts. Clearing it restores the default; it can be changed while the Ticket is not started.

**Blocker**:
A Ticket that must be merged into its Epic's branch, or skipped, before another Ticket may be taken.
_Avoid_: dependency, prerequisite, parent

**Frontier**:
Every Ticket that can be taken right now: not started, not held by a Chat, and with every Blocker resolved.
_Avoid_: ready queue, backlog, next up

**Run**:
One pass of the loop over an Epic, starting a Chat for each Frontier Ticket up to its parallel limit, then its Review when it names Reviewers, until nothing is left to start or it is stopped.
_Avoid_: job, batch, execution, cycle

**Paused**:
True of a Run that starts no new Chats while those already working carry on, either by hand, because its Agent's usage ran out, or because storage is low. Automatic pauses resume once usage resets or enough space is available.
_Avoid_: stopped, suspended, halted

**Claim**:
The record that a Chat holds a Ticket.
_Avoid_: lock, lease, assignment

**Verdict**:
What a Chat records about the Ticket it holds, either _complete_ or _skip_ (the codebase has made the Ticket moot); the only account of outcome the loop reads.
_Avoid_: result, status, exit code

**Usage window**:
One of an Agent's rolling usage allowances, such as its five-hour or weekly window.
_Avoid_: quota, rate limit, limit

**Reset**:
A credit from an Agent's provider that restarts a Usage window early when redeemed, and expires if unused.
_Avoid_: reset credit, refill

**Note**:
A durable message an Agent or the user attaches to a Ticket: a decision, an answer the Ticket asked for, or a hand-off. Stampede attaches its own, and a refused Landing becomes a Note on the Epic.
_Avoid_: comment, log, message

**Setup Command**:
What makes a fresh Ticket Worktree or Integration Worktree runnable, decided for each Epic when its Tickets are written.
_Avoid_: bootstrap, provision, install

**Ticket Worktree**:
The git worktree one Ticket is worked in, cut from its Epic's branch.
_Avoid_: workspace, sandbox, checkout

**Integration Worktree**:
The one worktree on an Epic's branch, into which finished Tickets merge one at a time and which the user inspects before Landing.
_Avoid_: main worktree, staging

**Resolver**:
A Chat started in the Integration Worktree to resolve a finished Ticket's conflicted merge.
_Avoid_: merge agent, merger

**Review**:
The last stage of a Run that names Reviewers, once every Ticket is merged or skipped: its Reviewers examine the Epic branch, then its Remediator deals with what they found. A Run has at most one.
_Avoid_: finalization, audit, QA

**Reviewer**:
A Chat a Review starts with one of its Run's chosen Rigs, in a throwaway worktree of the Epic branch, to record Findings and then report.
_Avoid_: critic, auditor, review agent

**Finding**:
A defect a Reviewer records against an Epic, which the Remediator accepts or rejects with a reason.
_Avoid_: issue, comment, bug report

**Remediator**:
The one Chat that, once every Reviewer has reported, judges every Finding and fixes the accepted ones in the Integration Worktree, after which its Run finishes.
_Avoid_: fixer, judge

**Landing**:
Merging an Epic's branch into the branch it was cut from, in the Project's own checkout, done by hand and refused rather than forced.
_Avoid_: merge, ship, release

### Changes

**Uncommitted changes**:
Every difference between the files on disk and the Project's most recent commit; what the Git section lists.
_Avoid_: unstaged changes, working changes

**Change marker**:
An indication beside a line in the editor that it differs from the most recent commit.
_Avoid_: git decoration, dirty marker

**Regroup**:
Squashing runs of consecutive commits on the current branch, each run chosen by the user, into one commit apiece, keeping their order and the branch's final tree.
_Avoid_: interactive rebase, autosquash

**Sync merge**:
A merge that brought the trunk's newer commits into a branch, such as one from origin/main; Regroup keeps it between runs unless one run squashes it with every commit below.
_Avoid_: upstream merge, back-merge

**Comparison**:
The changes a Source branch has made since it split off a Target branch; what the Compare section lists.
_Avoid_: branch diff, compare, diff

**Target**:
The branch a Comparison measures against, such as the branch a pull request would merge into.
_Avoid_: base, base branch

**Source**:
The branch whose changes a Comparison shows, such as a pull request's branch.
_Avoid_: head, compare branch, feature branch

### Pull requests

**PR review**:
Examining one GitHub pull request in Stampede as a Comparison and answering it on GitHub with Draft comments; unrelated to a Run's Review.
_Avoid_: review, code review

**Draft comment**:
A comment on a line or range of lines of a PR review's Comparison, kept in Stampede until sent to GitHub.
_Avoid_: pending comment, note, Finding

**Displaced**:
True of a Draft comment whose line changed when the Source moved, so it can't be sent until moved or deleted.
_Avoid_: outdated, orphaned, stale

**Suggested**:
True of a Draft comment a Chat wrote, until the user accepts or edits it; it can't be sent until then or deleted.
_Avoid_: proposed, AI comment, agent comment

**Viewed**:
True of a file in a PR review that the user has marked as looked at, until the Source changes it.
_Avoid_: reviewed, seen, read

### Layout

**Project rail**:
The column of Home and open Projects, with Worktree Projects nested under their repository, marks for attention and live Runs, and an expanded view with the Attention list and each Project's Tabs according to Tab placement. On a phone it slides in from the left over the current Tab, always expanded.
_Avoid_: project list, project sidebar

**Tab placement**:
The choice of where open Tabs appear, made independently for Chat tabs and all other Tabs. Each group can appear beside the main window's content, above it on desktop and below it on a phone, in the Project rail or in both places.
_Avoid_: tab visibility, tab mode

**Tab**:
One thing open in the main window, such as a Thread at Home or a Project’s Chat, Terminal, file, diff, Epic, Browser or Artifact.
_Avoid_: pane, panel, view

**Chat tab**:
A Tab showing a Chat; it carries the Agent's logo and changes appearance with Agent status.
_Avoid_: agent tab, chat view, conversation tab

**History**:
The collection of a Project's past Sessions, including Ended Sessions and Sessions from its local Worktree Projects, ordered by most recent activity. A search in History also reaches open Chats and Sessions elsewhere on the Host.
_Avoid_: Chats, past chats, recent chats

**Epic tab**:
A Tab showing one Epic: its Brief, its Tickets and their Notes, its Run, and Landing.
_Avoid_: board, epic view

**Editor tab**:
A Tab showing one file in the editor.
_Avoid_: file tab, buffer

**Live preview**:
Markdown editing that shows the text formatted, except on the lines being edited, which show their source.
_Avoid_: WYSIWYG, rich text, live mode

**Diff tab**:
A Tab comparing a file against a commit or across a Comparison; editable when showing Uncommitted changes, read-only for history.
_Avoid_: diff view, diff tile

**Changes tab**:
A read-only Tab stacking every file's Uncommitted changes against HEAD, each under a header with its counts; opened from the Tray or the Git section.
_Avoid_: review tab, multi-diff

**Split**:
Two groups of Tabs shown side by side in the main window, each with one visible Tab and only one side focused at a time.
_Avoid_: tile, pane

**Launchpad**:
What a Project's main window shows when it has no Tabs: the ways to open one, such as its Rigs and recent Sessions.
_Avoid_: start screen, new tab page, empty state

**Sidebar**:
The collapsible panel beside the main window, showing one section at a time: Files, Artifacts, Git, Compare, or Epics. At Home it holds the Assistant’s controls and Automations. A plain folder always offers Artifacts, a repository only while it holds one. On a phone it slides in from the right over the current Tab.
_Avoid_: explorer, wing, panel; never call its sections "tabs"

**Needs attention**:
True of a Tab whose Agent is waiting, or is done and not yet viewed on any Device; of an Epic whose Run paused or finished or whose Landing was refused; and of an Automation with a failure or blocker, or a notification no Device has shown. Reports held up for one reason need it once, until they are delivered or dismissed.
_Avoid_: unread, alert

**Attention list**:
The list of Tabs and Automations that need attention, grouped under Home or by Project and worktree, longest-waiting first, at the top of the expanded Project rail. Collapsing a Project never hides its rows here; with the rail collapsed, its toggle carries the count.
_Avoid_: notification center, inbox

**Peek**:
A card opened from an Attention list row that shows a Chat's latest message and any request it is waiting on, and lets the user answer without changing the Focused Project.
_Avoid_: preview, popover, quick look

**Composer**:
A native text box for writing input that is sent into a Terminal or a Chat all at once.
_Avoid_: input box, prompt box

**Tray**:
The row above a Chat's Composer showing its Subagents and other background work at a glance.
_Avoid_: dock, status strip, status line
