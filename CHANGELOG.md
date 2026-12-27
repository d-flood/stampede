## 0.19.1

- Sending a message now scrolls the Chat to the bottom and follows the reply, even if you were reading earlier messages.
- You can now click Reload after an update while Settings is still open.

## 0.19.0

- General now switches to Home’s default Rig even if it can’t prepare a summary, and you can close its Chat and start a fresh Session on another Rig. On phones, Home stays in the Project rail and leaves more room in the header.
- Point at a message in a Chat, or tap it on a phone, to see when it was sent. Google Antigravity doesn't record message times, so its Chats don't show them.
- History no longer shows a blank row for an OpenCode Chat in a worktree that was closed before its first message.

## 0.18.0

- Settings → Agents now shows which account each Agent is signed in to, lets you sign in, sign out and switch accounts, and shows live progress while an Agent installs, with a Cancel button. You can also switch or remove OpenCode accounts there.
- Home respects exclusions across local worktrees. Automations pause for review when a checkout, integration account or approved program changes.
- Home now pauses Automations that name a new file in an excluded Project through an alternate directory path.
- Automations can now use Logic to compare integration results and act only when something changes, without installing Python. An Automation can also run a program or script of yours at a set time, once you approve that exact program.
- Have an Automation leave its message in an open Chat or a Home Thread instead of notifying you, with an optional notification when it arrives. If it can't be delivered, the Attention list opens that occurrence, where you can retry or send it elsewhere without running the Automation again.
- From the welcome screen or Open Project, go up a level, browse subfolders, or create and open a new folder. On Windows, both editions start in Documents by default and offer shortcuts to Documents and Desktop.
- Home can now find a memory from a phrase that shares no words with it. Turn on Recall by meaning in What Home knows to download a 29.5 MB model that does the matching on your Host, without sending anything to another service.
- Ask Home to remember something and it keeps it across Threads, Rigs and restarts, with an Undo in the Chat. Open What Home knows to write its personality, your preferences and its instructions, review changes it proposes, and correct, pin, forget, trace or export its memories.
- Ask Home what needs attention across this Host’s Projects and follow its links to the conversations behind the answer. You can exclude Projects and review Chat drafts before sending them.
- Home is now the first tile in the Project rail. Open Threads in the main window, manage Home from the Sidebar, and use Ctrl+Shift+` to switch back to your last Project.
- Home now recalls the few memories that matter to a message, picks up clear facts as you talk with a link to where you said them, marks its guesses for you to confirm, and never relearns what you corrected or forgot from the same message. Turn on Temporary for a New Thread to talk without your memories, or leaving any.
- Ask Home to find, write or connect to an MCP server, on this computer or remote. You review it before anything starts or connects, see how far the connection gets and repair it, and choose which tools Home may use on any Rig; other Chats never see them.
- Finish setting up an MCP server for Home from any Device: review how a missing program such as uv is installed, and enter a server's secrets straight into this computer's protected storage, where no Chat sees them. Anything that needs you at the computer waits in a Terminal, and setup carries on from there.
- Ask Home, or any Chat, to keep a procedure as a skill or reusable script for Home. You review its exact text and where it came from at Home; approved skills are read when needed, and only you can run a script.
- Open Home from any Project with its button or Ctrl+Shift+`: one Assistant per Host, shared by your Devices, with separate named Threads. The Drawer still keeps your one-off Chats and Terminals.
- Home and Project Chats can create worktrees and start independent Linked Chats in them on the Rig you choose. You can see and cancel queued work.
- Home and Project Chats can follow up with Linked Chats and summarize their results. Take over with your first message or a click, and hand back when ready.
- Turn on Memory consolidation in What Home knows and choose a Rig and turn limit. Home learns from new messages, shows what each pass used and learned, and asks before replacing anything you settled.
- General summaries, commit drafts and other one-off OpenCode requests now use the same Chat endpoint as regular messages.
- OpenCode now shows as ready without signing in and marks free models in the model picker. To use OpenCode Go, open Settings → Agents and choose “Sign in for OpenCode Go” from OpenCode’s menu.
- Automations can now repeat on chosen days or every so often, or start when a Chat waits for you, a turn finishes, a Run finishes or a Ticket merges. Each shows its next time, time zone and what happens if it's late.
- Ask a Chat in a Project to remind you at a time, approve the notification it proposes, and Stampede sends it even after you close the Chat. Review, edit, pause, run or cancel reminders from the Chat or from Automations at the foot of the Project rail.
- Remove a Thread or turn an Assistant off after seeing exactly what ends, what pauses and what stays, and send affected Automations somewhere else instead. A Temporary Thread can now suggest a reminder or Linked Chat, and only the text you review and keep outlasts it.
- Stampede Work from the Microsoft Store now finds Google Antigravity and Codex in their default install folders and recognizes sign-ins completed outside Stampede. Setup no longer blames the internet connection when it can’t find an Agent.
- General keeps the conversation going across fresh Sessions with automatic summaries. Choose a Rig for each new Thread and continue it later with a Handoff or a clean start.
- Ask Home to use one of its integrations at a later time, approve the exact call, and this computer makes it once with every Chat closed and keeps what the server answered. Each integration shows the Automations that depend on it, can be turned off or have its last working version restored, and any change to it stops them until you review them again.
- Ask Home to warn someone and sign them out five minutes later through one of its integrations, as a single Automation you can extend or cancel from any Device. The sign-out happens only after proof that the warning was on screen for five full minutes and that the same sign-in is still there; otherwise it is dropped and the Attention list says why.
- Ask Home for a recurring briefing on what changed since its last report: a new Chat that can only read writes it when there is something new, and a report that couldn't be delivered is kept and sent again as it was. An Automation can also send a message to an open Chat's Agent once you approve the exact text.
- Windows installations now include the Monty license alongside Stampede.
- Windows no longer occasionally closes a running Agent or Terminal while Stampede saves its state.
- Stampede Work can open full Terminals in a Project or the Drawer, from Advanced in New Tab, the Command Palette or Ctrl+Shift+T. In either Edition, Settings → General → Terminal in New Tab chooses for each browser whether Terminal sits beside your Rigs.

## 0.17.0

- Agent updates no longer wait for your Chats to finish. A Claude Code Chat still on an older version offers a restart that keeps the conversation.
- Agents can keep working while a Subagent runs on another Rig, check its progress and messages, or wait for its report. Stampede delivers the report automatically, even if the calling Agent has finished its turn.
- Compute jobs reuse Rust build output on each destination, kept apart per repository and slot, so repeated checks start warm without seeing another job's files. Idle caches are bounded by `compute_cache_max_gib` and `cache_max_age_days`.
- In Settings › Compute, add computers you already reach over SSH, declare capabilities such as CUDA, check them and allow repositories to use them, so independent jobs run side by side across this Host and those computers up to each one's limit. A lost connection or missing tool is reported apart from a failing command, and a job that may still be running is never rerun.
- Agents can run a build or test command on a private copy of a Chat's worktree, including uncommitted changes, and get back its exit code, full log and requested files such as failure screenshots, even when it fails. Turn on Compute for a repository in Settings › Compute; jobs wait for a free slot, and the Chat's Tray shows where each runs and why it waits, and lets you cancel it.
- Ctrl+W and Cmd+W close the correct Tab when focus is inside an Artifact, Browser preview, HTML preview or interactive Chat response. New Tab and Command Palette shortcuts also work there.
- Chat now describes Stampede actions in plain language as they happen and in the conversation history. Expand an action to see its technical details.
- Cloud Hosts are retired: worktrees are always local, and Stampede no longer contacts Fly.io. If you used them, Settings › Cloud Hosts lists the Sprites this Host recorded and explains how to rescue their commits, files and Sessions before deleting them yourself, since they may still bill you.
- Scrollbars now match your theme instead of showing a white track on hover, and the Project rail no longer shows one.
- Messages appear in the Chat the moment you send them, and say when they are still waiting for the Agent to read them. Launching a Chat no longer holds up the rest of the window, and Chats with very long commands open faster.
- Settings shows live progress while Stampede and Agents update, including how much of a Stampede download is done. You can start more updates while one runs, and they take turns.
- On Windows, closing a Terminal no longer occasionally warns about Stampede's own processes as if they were your commands.

## 0.16.0

- An Agent delegating to a Rig can now override its model or effort for that one task, and can follow up with a Subagent that has already returned, which continues its conversation with the settings it ran with. Each call gets its own row in the transcript; opening any of them shows the whole Subagent conversation, and its header shows the model and effort that ran.
- Returning to Stampede on a phone that has been asleep reconnects sooner, so the Chat you tap no longer waits on a dead connection.
- Long Chats now open at their latest messages almost instantly, however long the transcript is, and earlier messages load in the background. Your reading position holds while they arrive.
- Google Antigravity Chats now stay alive across Stampede restarts instead of being interrupted, and restarted Chats preserve running-shell, wait, and background-task feedback across Claude Code, Codex, OpenCode, and Antigravity.
- A Subagent's Prompt now expands in every browser, and expanding it, or anything else in a Chat that is scrolled to the latest reply, no longer jumps the view to the bottom. On narrow screens a Subagent's task keeps its room in the transcript, with its status on a second line.
- A Claude Code Workflow now has its own view: its Subagents grouped by phase, with queued ones, retries and a done count, and a Tray chip that shows the current phase while it runs. Codex's `ultra` effort now says that it delegates to Subagents.

## 0.15.3

- Tables in the Markdown and Write views of a Markdown file, and in Epic and review drafts, no longer break words and numbers mid-way in narrow columns. Wide tables now scroll sideways inside their own frame, as they do in Preview.

## 0.15.2

- Report content now appears only in Microsoft Store installations. In Settings → General, you can report a response to your AI provider or contact the Stampede developer.

## 0.15.1

- Older Tauri versions of Stampede Work no longer receive in-app updates. Use the current installer to switch to the tray version.

## 0.15.0

- Git and the Changes tab show added and deleted lines across all uncommitted changes. Compare shows totals for the whole Comparison, including files marked Viewed.
- Claude Code, Codex and Copilot Chats now follow Main into local Git worktrees and back. If Stampede can’t verify the reported checkout, the Chat explains why and disables Project actions until verification succeeds.
- OpenCode Chats now follow Main into local Git worktrees and back. Devices focused elsewhere stay put, and each Project keeps its Website access and Snapshots.
- Tab placement now applies on phones: Tabs set to the Project rail leave the bottom strip and appear in the Projects panel. The rail now lists every Project's Tabs without a collapsible count.
- The expanded Project rail now highlights the path from the Project through its worktree to the focused Tab.
- On desktop, move Chat tabs, other Tabs, or both to the Project rail to reclaim the top row. Click the focused Project’s icon in the collapsed rail to switch Tabs or worktrees.
- Choose whether Chat tabs and other Tabs also appear in the Project rail under Settings → Appearance. You can manage Tabs and drag them into a Split from the rail.
- History remembers a Session’s verified checkout across restarts. If the checkout disappears or is replaced, choose where to continue, with an explicit Fork when the Agent can’t resume there.
- Browse older Sessions in History or search across the Host for open and past Chats. New Tab now has one History shortcut, and the Launchpad keeps your five most recent Sessions.
- Chats stay in opening order as Agents reply. Matching Tabs highlight together, the Focused Project stands out, empty alerts disappear, and long filenames and comparison names leave room for controls.
- Stampede Work supports installation and updates through the Microsoft Store. Report harmful AI-generated content from Settings → General.
- Keep History in place as it refreshes and preserve rail actions, Peek and Chat focus across checkout changes. Improve Git totals, checkout recovery and warnings about work lost when deleting a worktree.
- Windows installers that capture output can now finish while the tray stays open.
- Both Editions now include a tray on supported desktops. Open the installed web app or browser, control the service independently, or install with `--no-tray` to skip the icon.
- Deleting a local worktree now warns about commits and files you could lose, including ignored files. Stampede keeps pre-existing branches and asks again if the work changes.

## 0.14.2

- A Cloud Setup that you run again no longer stays marked as running after it finishes.
- A command you opened in a Chat keeps showing its output after Stampede reconnects.

## 0.14.1

- On a phone, Stampede fits the screen exactly, so the page no longer scrolls a little up and down.

## 0.14.0

- Reopening Chats with long command output or nested Subagents uses less memory and loads faster.
- Status marks and inactive Tabs use fewer browser resources, and the Project rail responds instantly to hover. Switching Tabs preserves Chat reading positions, Editor history, queued saves, and Terminal scrollback.
- On Linux, an idle Host uses less memory after startup and when the last Device disconnects.
- Chats now show background work while Claude Code is monitoring something, such as a CI run or a log.
- Stampede starts faster, opens long Sessions and large directories more quickly, and uses substantially less memory in both the browser and Host across long Chats, Terminals, and Projects.
- Claude Code Chats keep their latest replies across Host restarts, and long thinking blocks use less temporary storage. On Linux, large Projects keep reporting file changes during rescans and reclaim memory as directories disappear.
- Files remembers whether to show ignored files across Projects and app restarts. Switching Tabs preserves drafts, Undo history and interactive pages.
- The Project rail keeps every open Chat under its Project, even when it also appears in Needs attention.
- Stampede uses substantially less Host memory when watching large Projects and keeping long Chats open, with no change to features or responsiveness.
- The Sidebar now remembers its width when you refresh or reopen Stampede.
- Drag the edge of the expanded Project rail to change its width. Each browser or desktop app remembers the width you choose.
- Use far less processor time while Chats are working, and keep the expanded Project rail responsive while replies stream in.
- Cloud Hosts now run on Fly.io Sprites 2 over plain SSH, with no CLI to install. Enter your Fly.io organization in Settings › Cloud Hosts and approve this Host's SSH key once.
- Chats now show background work, not active work, while their Agent is only sleeping or polling until something else finishes.
- Stampede uses less memory and starts watching large Projects faster.

## 0.13.0

- New animations show when an Agent is working, running background commands or waiting for your reply, and the dinosaur now fills its app icon.
- Chats list only the Artifacts they touched, and Agents are guided to show images and videos directly in Chat.
- Reopened Chats remember their Rig and settings, and the message counter now lets you search your messages.
- Stampede on phones reconnects sooner after waking and keeps your workspace and unsaved edits when you rotate.

## 0.12.0

- Jump to latest now skips straight to the bottom of a long Chat and stays there as messages finish loading.
- Look for ∞ persistent under Effort in Codex Chats and Rigs for long-running tasks. You can also choose it with `/effort persistent` on supported models.
- Stampede loads the visible Chat first after a reload and opens large directories faster. Sending the first message in a large Project also does less work to save its Snapshot.
- Stampede has a new folded-paper dinosaur, a refreshed workspace, and compact usage meters that keep each provider’s limits in view. Choose New document to write with rich formatting, or switch to Markdown for live editing.
- Snapshots reuse committed files from Git and save smaller files first when a Project exceeds its limits. Open the shield beside the Project name to see which files were skipped and why.
- The Sidebar now shares the window background with the collapsed Project rail. Hover over Usage to compare limits and reset times, and use the desktop effort menu to adjust speed without reopening the model list.
- Choose a model, set effort, and adjust available speed and Ultracode options in one Composer popover. The shield opens a separate permission menu.
- Warnings in Chats, Epics, and Tickets now appear inline with a small icon. Git and Compare use clearer headings and quieter error messages.
- Settings → Agents shows a quiet Sign in link instead of a button for Agents whose sign-in Stampede can't check, so they no longer look signed out.
- Chats no longer go missing from the Project rail while the pointer or keyboard focus rests on it. A working Chat's activity line also keeps its height now, so the rail stops jumping as activity changes.
- Project tiles now show two initials. Generate a folded-paper icon in the icon picker, or choose a Rig and enable automatic icons for new Projects in Settings → Projects.
- Add a browser on another computer from Settings → Browser so Agents can use it over Tailscale. Ask for a browser by name in a Chat, or choose the default.
- Rewind lets you choose the conversation, files, or both. Stampede previews file changes and uses Project Snapshots for every Agent, so rewinding the conversation alone always leaves files unchanged.
- Both editions now share Work’s typography, spacing and refreshed buttons. Turn on Compact lists in Settings → Appearance for tighter desktop rows in Files, search results, Git and Compare.
- Sidebar position moved from General to Appearance in Settings. Your saved choice stays the same.
- Settings → General now lists each installed Agent's version and can update every Agent with one click on any Home Host, not only in Stampede Work.
- The Stampede dinosaur now has a transparent background in browser tabs and desktop app icons.
- The paper dinosaur unfolds once per session on the welcome screen in both editions. It stays still when you prefer reduced motion.
- The Project rail and right Sidebar now share one background. Buttons and badges have clearer states, and simple progress rings, raised hands and dots replace the dinosaur animations and their appearance setting.

## 0.11.0

- Stampede Work can set up Codex, Claude Code and Google Antigravity before you open a folder, without showing a Terminal. Settings now checks for Agent updates and lets you apply them together.
- Stampede Work now checks for desktop updates and lets you update the app and its bundled Host together in Settings → General. Update everything installs Agent updates first, then restarts Work.

## 0.10.1

- Stampede now cleans up Snapshot history older than 30 days even for closed Projects. Older history can expire sooner to fit the shared 8 GiB budget, adjustable with `storage.snapshot_history_max_mib`.

## 0.10.0

- Settings → Browser now installs OpenCode Browse and pairs it automatically once you approve the extension. If pairing stalls, you can copy a one-time code from Settings.
- Stampede skips Snapshots for Projects that include your entire home folder or start at the root of a drive. Open a smaller folder as a Project to keep file restores available.
- Copilot and Google Antigravity Chats now show the interruption notice before marking a stopped turn as done.
- Stampede checks available disk space before copying files and warns you when a Project exceeds the Snapshot limits of 1 GiB or 100,000 files. You can adjust the size limit with `storage.snapshot_max_mib`.

## 0.9.3

- Claude Code and Antigravity now default to Stampede for quizzes and interactive visuals. Ask for a Claude Artifact to use Claude’s own tool.
- Codex Rigs now get instructions to use Stampede Artifacts and inline previews for quizzes and visualizations, so you can open them in Stampede.
- Windows Updates wait for temporary file locks to clear when installing a new Release.

## 0.9.2

- Reliably open HTML files in plain folders in Preview, even when Git status arrives late.
- Automatically reload once when Stampede encounters a fatal frontend error, such as a failed load during an Update.

## 0.9.1

- Stampede Work packages the production Host for its macOS and Windows installers.

## 0.9.0

- Stampede Work ships as a desktop app for macOS and Windows, with the Host bundled and command-line installation that verifies the Release signature.

## 0.8.1

- Google Antigravity swarm actions and board messages now appear by name in a Chat's Activity, with clearer approval prompts.
- Use Check now in General settings to check for a new Release, even when automatic checks are off.

## 0.8.0

- Every Agent can search the text of Project documents, including PDF, Word and Excel files, and return matching paths with snippets.
- Artifacts can save progress across Devices in a readable JSON file beside the Artifact folder.
- Pages an Agent builds are now Artifacts in the Project's `.stampede/artifacts` instead of Canvases; each opens beside the Chat as it is made and passes its script errors back to that Chat. A Canvas from an earlier Chat can still be kept in the Project from its card in that Chat.
- The Artifacts section lists the quizzes, review tables and other pages your Agents build in `.stampede/artifacts` (in repositories, the section appears once they hold one); each Artifact runs on its own origin, reloads when its files change and is kept from the internet until you allow it. Artifacts lead back to the Chat that last changed them, open from Chat turn cards, and can be reordered, renamed, downloaded or copied into a folder; HTML files in plain folders open as previews and can be moved to Artifacts.
- PDF, Word, Excel and CSV files now open as read-only previews, and on the Host's own computer any file can be opened in its usual app from Files or a preview's header.
- Search in Files now finds text inside a Project's PDF, Word (`.docx`) and Excel (`.xlsx`) files alongside plain text files, using a disposable full-text index kept in Stampede's own storage. Choosing a document result opens its preview Tab.
- Markdown Preview offers Plain, Report and Book document themes, remembered on each device, and a Print action that prints or saves as PDF only the document, dark on white.
- Move a Drawer Chat and its files into an open Project. If any names already exist there, the Chat stays in the Drawer with its files.
- The Drawer, now also opened from a button beside Settings, holds Chats that belong to no Project: start one from any Rig for a quick question, in a scratch folder Stampede keeps for it, without leaving the Project you are in.
- An empty Drawer offers your Rigs and, where available, a Terminal, so a quick Chat starts in one click.
- Settings has an early preview of Stampede Work, an Edition for knowledge work that leaves out the developer tools. Its official release will come later.
- A file's menu in Files offers to go to the Chat whose turn last changed it.
- Git appears as soon as you run `git init` in an open Project, and a Mac without the Command Line Tools no longer keeps asking to install them.
- When no Agent is ready, a Project's Launchpad shows which Agents are installed and signed in, and runs each Agent's own installer or sign-in in a Terminal Tab that closes itself on success.
- Agents in plain folders now receive guidance on writing documents, respecting Office lock files, and asking before external actions.
- Markdown files now have a formatting toolbar in Source and Live preview for headings, emphasis, lists, quotes, code, links and tables. Tables keep their columns aligned as you edit them, and quotes typed in prose become curly quotes.
- Agents can edit Snapshot-protected files in a plain-folder Project without pausing for approval.
- Every Project Chat now tells its Agent up front where to create Artifacts such as playable quizzes. Chats also identify their available tools for inline visuals and questions.
- The expanded Project rail now names each Project and nests its open Chats and live Runs under it, then each worktree with its own Chats, below Needs attention. Collapse any Project to tuck its rows away; each Device remembers which.
- "Restore files…" on a user message puts the whole Project's files back as they were before that message, and a Chat now names any file a turn changed that Snapshots couldn't protect. Snapshots older than 30 days expire.
- A Run no longer sometimes runs a failing Setup Command twice for the same Ticket.
- Dragging Projects, Rigs and Clips into order now slides the other rows aside smoothly, and Rigs and Clips can also be reordered from the keyboard. Settings now lists Clips so they can be dragged.
- Stampede now records a Snapshot of a Project's files, kept outside the Project, before and after every Agent turn. "Restore…" in a file's menu in Files brings the file back as it was in any Snapshot.
- Agents can now share a Stampede-owned Chrome or Edge browser profile through OpenCode Browse, keeping everyday tabs and logins untouched while sharing sign-ins and extensions across every Agent. Open Settings → Browser to install Browse, launch the Stampede browser, add the extension, and pair.
- A done Chat nobody has viewed now shows the same unseen or failed mark as its Attention list row on its Tab, in the Project or the Drawer, and in the Chats list, Launchpad and Command Palette.
- Agents now ask before using a website in the Stampede browser: allow reading or acting once for a Project, or for one Drawer Chat. Review, change or revoke these grants in Settings → Browser.
- Moving a Drawer Chat to a Project on Windows now waits for temporary locks on its folder to clear.
- Export Markdown to Word with a professional house template. Stampede offers to install the converter on your first export.

## 0.7.0

- Expanding the Project rail now opens the Attention list beside the Project icons: what needs attention on top, kept together by Project and worktree, then live Runs and every other open Chat, newest first, each on one row that names its Project.
- Attention rows show why Chats need attention and how long they have been waiting or done. Use the leader key followed by n to step through what needs attention, most urgent first.
- The Attention list explains paused and finished Runs, refused Landings and failed Cloud Setups, and opens their Tabs.
- Peek at a Chat from its Attention list row to read its latest message, answer what it waits on, or send a short reply without leaving your Tab. Press Space on a row or use its Peek button; on a phone, long-press the row.
- On a phone, Stampede opens to the Attention list, and Back from a Tab returns to the list. Notifications still open their Tab directly.
- A phone's Projects sheet shows the Attention list beside the Project icons, and the Attention list button gives way to a count on the collapsed rail's toggle and on a phone's Projects button. Turn push notifications on or off in Settings, General.
- HTML an Agent renders in a Chat or a canvas now shows its script error above the frame instead of silently leaving content missing.
- Script errors in a Chat’s rendered HTML cards and canvases are relayed to its Agent with your next message, once per render.

## 0.6.0

- **New Chat from here…** now offers Fork and Handoff: Fork continues the conversation with its full context from its latest finished turn, even mid-turn, on any Rig of the same Agent.
- Handoff now works mid-turn and from Dormant Chats without adding to the source Chat’s history. Cancelling a Handoff leaves the source turn running.
- History draws the current branch beside main: each commit's dot shows whether it is on main, pushed, or only on this computer, and main's newer commits appear in their own lane.
- Ask a Side question in any Chat with `/btw` or **Ask as side question**, even mid-turn: the answer appears in a card above the Composer without interrupting the turn or joining the conversation. Follow-ups see earlier answers, and each answer can be copied, inserted into the Composer or forked into a new Chat.

## 0.5.0

- When moving a Chat to a new worktree, choose whether to move its uncommitted changes or leave them in the original Project.
- Choose Copilot Fusion and its available effort levels in Rigs and Chats to let GitHub Copilot route and combine models for each task.
- The Git section shows checked-out submodules: pick one to stage, commit, push and browse its History, and see each submodule's new commits and changes beside the Project's. Diffs of files inside a submodule now compare against the submodule's own commit.
- Play and seek in audio and video files directly in Tabs, including MP3, MP4, and WebM. Media streams from the Host without loading the whole file into memory.
- Opening chat media or attached images in the installed app now shows them in a closable viewer instead of trapping you on a full-screen page.
- Reopening Stampede on a phone reconnects within seconds instead of sometimes staying on Reconnecting… until the app is restarted.
- OpenCode Chats no longer end a turn early, missing its last message, when the event stream reconnects just as the turn finishes.
- OpenCode 2 is now a full Stampede Agent: OpenCode Chats share one Stampede-managed daemon, use Stampede's tools, approvals and Subagents, participate in Epic Runs, fork, rewind conversations and file edits, run native `!` shell commands, refresh their context meters after compaction, and survive restarts. Their Sessions, including TUI ones, show in Session search, and OpenCode Rigs can draft commit messages and show Go and Console allowances in Usage.
- Restore Antigravity's timed-out Subagents after a restart when Stampede still has their delegation reports.
- Avoid Windows worktree removal failures caused by concurrent Git status reads.

## 0.4.1

- Installing Stampede on Windows now registers its sign-in Scheduled Task, and `stampede uninstall` no longer fails with a missing batch file.

## 0.4.0

- Google Antigravity Rigs can now draft commit messages, and new Antigravity Rigs can delegate to other Rigs by default, in line with Google's updated terms. Existing Rigs retain their tool settings.
- Experimental native Windows 11 (24H2 and later) x64 Hosts now support Windows Projects, Terminals, Chats, Epics and Runs. Configure the Terminal shell in `config.toml`; Editor saves preserve existing line endings, and Codex interpreter commands display the full command.

## 0.3.0

- The Composer's working comet now glows softly above its top edge instead of being cut off by the transcript's fade.
- The Launchpad shows Rig cards again in place of its composer, so a new Chat always starts in the full Composer with slash commands, file references and the real model picker. Terminal, Browser and Open file are now cards too.
- Clean up macOS Tailscale previews reliably on exit.
- Ship signed macOS binaries for Apple Silicon and Intel, with `install.sh`, `launchd` user service management, and self-updating Releases on macOS 13 and later.
- Show each model's full display name and version in live Chat model pickers across all Agents, and label Claude Code's default option with the concrete model it resolves to (such as `Default (Opus 5.5)`).

## 0.2.0

- Support pinned language servers, native system font discovery, Cloud Host creation from Apple Silicon, and holder detection during updates on macOS.
- Open Project now lists folders in your home folder by default, skipping hidden ones; choose other locations in Settings → Projects.
- Usage meters in the sidebar now stretch to fill the available width.

## 0.1.1

- Fix Copilot billing usage sometimes reverting to an older amount after a Chat turn.
- Fix Stampede failing to start ever again if it was stopped during its very first start.

## 0.1.0

- The first public Release of Stampede: install it on Linux with one command, and update it from Settings with one click.
