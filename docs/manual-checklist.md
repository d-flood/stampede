# Manual checklist

Run at milestones against an installed Stampede (`stampede install`), opened at its tailnet URL.

## 1. Real Agents: status and recovery

- [ ] Launch a Claude Code Rig. Its Chat tab shows _working_ during a turn, _waiting_ at a permission prompt or question, and _done_ when the turn finishes.
- [ ] Do the same with a Codex Rig.
- [ ] Reboot the Host. Each Chat restores its Agent session, with an interrupted turn marked for attention.

## 2. Pixel push notifications

- [ ] On the Pixel, open the tailnet URL in Chrome and install the PWA.
- [ ] With the PWA in the background, an Agent turning _waiting_ and then _done_ each arrive as a push notification.
- [ ] Tapping a notification opens that Tab.
- [ ] No notification arrives on a Device already showing that Tab.

## 3. Gboard typing and the Composer

- [ ] Typing with Gboard straight into a Terminal shows no autocorrect or suggestions, and commands arrive unmangled.
- [ ] Voice typing into the Composer, then Send, delivers the text as one input followed by Enter.
- [ ] Insert pastes without Enter, and a multi-line draft arrives as one input.
- [ ] Typing `;` after a space with Gboard opens the Clip menu, and tapping a Clip replaces `;name` with its text at the caret.

## 4. Host reboot

- [ ] Open a Terminal and a Chat, each with output on screen, then reboot the Host without logging in.
- [ ] The tailnet URL loads after the reboot.
- [ ] The Terminal returns as an Ended Terminal showing its last output; the Chat restores its transcript and session.
- [ ] Sending a new message continues the Chat; dismissing the Ended Terminal removes it.

## 5. Chats

Use a throwaway Project and repeat each applicable item with Claude Code and Codex. Check both desktop and the installed Pixel PWA.

- [ ] Every Rig opens a Chat from New Tab, the Palette and shortcuts, on desktop and phone; model, effort, speed, Ultracode, mode and account match the Rig.
- [ ] Start a TUI manually in a Terminal; it receives no Stampede hooks, status, attention, resume or handoff controls.
- [ ] Ask a Claude Code Rig to review with Codex and fix issues; the review appears as a subagent, and Claude receives its findings and applies fixes. Repeat with Codex calling Claude Code.
- [ ] Answer a delegated rig’s approval in the calling Chat; stopping the caller stops its delegated work.
- [ ] Ask a Rig to delegate with another model and effort, then to follow up with that Subagent; each call adds its own row, either row opens the one conversation, and its header shows the model and effort that ran.
- [ ] A running turn shows working.
- [ ] A pending request shows waiting.
- [ ] A finished turn shows done.
- [ ] An unseen waiting or finished Chat appears in Attention and sends a push; tapping it opens the Chat.
- [ ] Allow a command approval from its docked card.
- [ ] Allow an edit approval from its docked card.
- [ ] Allow an approval for another tool from its docked card.
- [ ] Deny an approval; the Agent stops that action.
- [ ] Type in the Composer during an approval; the Agent receives the denial and instruction.
- [ ] Choose Always allow, shorten a command prefix, and keep This Chat scope. Claude reuses the prefix; Codex offers an exact-command session allowance.
- [ ] Choose Always scope with a shorter prefix; a new session reuses it.
- [ ] Approve a compound command with a separate rule for each part. For Codex, restart Codex before checking the additional persistent rules.
- [ ] Answer a question by tapping an option.
- [ ] Answer a question by typing your own answer in the note field, without picking an option.
- [ ] Select several answers on a multiple-choice question.
- [ ] Work through a multi-question card; each answered question collapses to a row showing the answer, and the Agent receives every answer.
- [ ] Send with a question unanswered; the Agent receives it as skipped.
- [ ] Reload the page partway through a question card; the answers given so far are still there.
- [ ] Type in the Composer during a question; the Agent receives the instruction with the answers given so far, and the transcript shows both.
- [ ] Approve a proposed plan; the Agent leaves plan mode and starts implementing.
- [ ] Choose Keep planning; the Agent remains in plan mode.
- [ ] Answer a pending request from one Device; the card clears on the other Device.
- [ ] Steer a running turn from the Composer.
- [ ] Queue a message; it starts only after the current turn finishes.
- [ ] Interrupt a turn; queued text returns to the Composer.
- [ ] Attach a photo from the Pixel camera; its thumbnail appears and the Agent can describe it.
- [ ] Attach a photo from the Pixel photo picker.
- [ ] Remove an attachment before sending.
- [ ] An image larger than 5 MB is refused with a message.
- [ ] `/model`, `/effort`, `/speed`, `/ultracode` and `/mode` update their chips and take effect.
- [ ] `/compact` reduces context fill; `/clear` is not offered and is refused when typed.
- [ ] An edit card opens its file in the Diff tab.
- [ ] Claude `/rewind` restores an Edit/Write change and removes the chosen prompt and later transcript; Bash and subagent changes remain.
- [ ] Codex `/rewind` removes the selected turn and later transcript, leaves files unchanged, and says so.
- [ ] Restart Stampede mid-turn; the Chat continues without missing transcript.
- [ ] Restart Stampede at an approval; the request can still be answered.
- [ ] Restart Stampede at a question; the Agent is told it went unanswered and asks again.
- [ ] Reboot the Host mid-turn; the session returns without re-running the prompt, marked interrupted and in Attention.
- [ ] Compare Claude five-hour and weekly meters with its TUI usage display.
- [ ] Compare Codex five-hour and weekly meters with its TUI usage display.
- [ ] Meter ages advance and reset when readings refresh; unavailable windows show no invented value.
- [ ] Reopen a past Session from History and verify its messages appear.
- [ ] With uncommitted changes, Move to new worktree; the Chat reopens in the new worktree Project with its history and the changes, and after sending its Composer note the Agent works only in the worktree. Repeat with Copilot.

Run results and unavailable checks: `epic/chats/22-manual-checklist.md`.

## 6. Loop

Use a throwaway Project and repeat with each available real Agent, Claude Code and Codex. Check desktop and the installed Pixel PWA. For restart and simulated Host-reboot checks, use a separate test server, data directory and Agent state; leave the installed service and other sessions running. Record unavailable Agents or Devices separately from passes.

- [ ] `/grill` reaches an agreed plan for a small Epic.
- [ ] `/create-epic` creates that Epic with the agreed Brief, then publishes its Tickets with the intended Blockers in a second turn automatically.
- [ ] The Setup Command succeeds in a fresh clone and is recorded on the Epic without asking for confirmation.
- [ ] Starting a Run at parallel 2 works two unblocked Tickets concurrently.
- [ ] Each worker is a Chat using its Rig's model, effort and permission mode.
- [ ] Desktop shows the Integration and Ticket worktree Projects under their parent.
- [ ] The phone Projects screen shows the same worktree Projects under their parent.
- [ ] Opening a worktree tile shows that worktree's Files, Changes and Ticket Chat.
- [ ] A pending worker approval appears in its Chat on the Pixel.
- [ ] Answering the approval on the Pixel lets that worker continue.
- [ ] A turn ending without a Verdict retains its Claim and Needs attention.
- [ ] A pending question remains available through the ordinary Chat UI.
- [ ] A conflicting merge opens a Resolver Chat in the Integration Worktree.
- [ ] The Resolver Chat uses the Run's Rig settings on desktop and phone.
- [ ] Resolving the conflict lets the serial merge queue continue.
- [ ] A TUI started manually in an ordinary Terminal has no Claim or loop status.
- [ ] Restarting the test server mid-turn preserves its Claims and Agent sessions.
- [ ] A still-running turn reattaches without receiving duplicate input.
- [ ] Pausing prevents new Ticket Chats from starting.
- [ ] Resuming starts the available Frontier Tickets.
- [ ] Stopping returns in-progress Tickets to the Frontier.
- [ ] Stopping preserves their worktrees and Agent sessions.
- [ ] Starting again reuses the kept worktree and session.
- [ ] Closing an in-progress Chat releases its Claim exactly once.
- [ ] A simulated Host reboot re-runs an interrupted claimed loop turn once.
- [ ] An ordinary Chat interrupted by that reboot stays interrupted and Needs attention.
- [ ] A second interruption of the recovered loop Chat Needs attention without another automatic retry.
- [ ] A paused Run receives no automatic reboot continuation.
- [ ] A Run naming Reviewers on both Agents reviews once every Ticket is merged, one Reviewer per free slot.
- [ ] Each Reviewer records its Findings from its own detached worktree, then reports.
- [ ] The Remediator judges every Finding, commits its fixes to the Epic branch, and the Run finishes.
- [ ] The Epic tab shows the Review's Findings and judgments on desktop and phone.
- [ ] Stopping mid-Review ends its Reviewers and removes their worktrees.
- [ ] Land is unavailable while a Run or merge is live.
- [ ] Landing refuses a dirty base checkout without changing it.
- [ ] Landing a settled Epic puts its commits in the base checkout.
- [ ] Landing removes the clean Integration Worktree and Epic branch.

2026-10-17: real Codex verification passed planning, parallel 2, approval/question cards, kept-session lifecycle, simulated reboot recovery and deduplication, Resolver merging, and Landing. Claude was unavailable at its session limit; phone UI checks used Pixel 8 Pro emulation, with the physical Pixel and installed PWA unverified.

Run results, observations and unavailable checks: `epic/loop/16-manual-checklist.md`.

## 7. Cloud Hosts on a real Sprite

- [ ] Turn on Sprites 2 for a Fly.io organization and enter its slug in Settings › Cloud Hosts. It names the `ssh` command that approves this Host's key; after running it, reopening Settings shows Ready.
- [ ] Paste a token from `claude setup-token` there and save it.
- [ ] From a branch with a Cloud Setup, create a worktree on a Cloud Host. The dialog names each step, then the new Project opens on its Cloud Setup Tab.
- [ ] Run a Claude Code turn and a Codex turn there.
- [ ] Leave it. Its tile shows Asleep within a minute; reopening it finds its Terminal where it was.
- [ ] Commit there. The commit appears in the parent's Git section.
- [ ] Regroup there. The Home Host's copy of the branch follows.
- [ ] Rebuild and reinstall the Home Host. The Cloud Host takes the new build with its Terminal alive.
- [ ] Delete the worktree. `ssh ORG@sprites.dev sprite list` is empty.

## 8. Windows Host

### Candidate build

To test an unpublished CI candidate build instead of the latest Release, download and extract the `windows-candidate` artifact from the latest Windows workflow run. With Python installed, put the extracted files under `candidate/latest/download/` and serve that directory structure on loopback in a separate PowerShell window:

```powershell
python -m http.server 8765 --bind 127.0.0.1 --directory candidate
```

In your installation PowerShell window:

```powershell
$env:STAMPEDE_RELEASES_URL = 'http://127.0.0.1:8765'
irm "$env:STAMPEDE_RELEASES_URL/latest/download/install.ps1" | iex
Remove-Item Env:STAMPEDE_RELEASES_URL
```

The override points the installer at the downloaded folder through loopback HTTP. Stop the local HTTP server when finished. This uses the same installer as the published one-liner (`irm https://github.com/d-flood/stampede/releases/latest/download/install.ps1 | iex`).

### Core checks

- [ ] Install with the published one-liner (or a candidate build above) on a default Windows 11 24H2 x64 PC, without administrator rights. Record what Defender, SmartScreen and Smart App Control do to the unsigned program; the local and tailnet addresses and Toolkit report print, and the Host opens.
- [ ] Reboot. The Host is down until login, then starts automatically. Lock Windows and confirm it continues serving; unlock and confirm `stampede status` reports it running.
- [ ] Open a Terminal. It runs PowerShell, renders an Agent TUI and a full-screen program (e.g. Vim) correctly, and handles Shift+Enter and Ctrl+arrows.
- [ ] Run a long-lived command in a Terminal; `stampede stop`, then `stampede start`. The Terminal reconnects with its output and command still running.
- [ ] Start a Chat from a Rig for each of Claude Code, Codex, Copilot and Antigravity. Send a turn, answer a permission request where offered, and confirm the result and Session can be reopened.
- [ ] Start a Run through one Ticket with a PowerShell Setup Command. The command runs in the new worktrees; the Ticket completes and merges.
- [ ] Apply an Update with a Terminal running. Its command survives, and the new Release serves. Record Defender, SmartScreen and Smart App Control behaviour.
- [ ] Run a WSL2 Host and a native Windows Host side by side. Both have distinct Host names, different ports, and open their own Projects.
- [ ] Open the Windows Host's tailnet URL from a phone over Tailscale while the PC is locked.
- [ ] Run `stampede uninstall --purge`. No login task, running Stampede processes, installed program, data, configuration, CLI command or Stampede Tailscale Serve route remains. Remove the now-unused Stampede bin directory from the user PATH if present.

## 9. Stampede browser

- [ ] In Settings → Browser, choose Install and set up. Confirm OpenCode Browse installs without a Terminal or changes to any Agent’s MCP settings.
- [ ] Approve the extension in the Chrome Web Store window Stampede opens. Confirm it uses Stampede’s own profile, pairs automatically and shows Ready in Settings.
- [ ] If the extension doesn’t connect automatically, use Show pairing code, copy the code into the extension’s options and confirm Settings shows Ready.
- [ ] Install another extension (such as a password manager) from the Chrome Web Store in the Stampede browser and confirm it persists after closing and reopening the Stampede browser.
- [ ] Sign in to a website in the Stampede browser.
- [ ] Have two different Agents (for example, Claude Code and Codex) act on that signed-in website and confirm both share the session while your everyday browser stays untouched.
- [ ] Put a folder of receipts in a plain-folder Project and ask an Agent to file them as an expense report on your expense website. Confirm it makes an Artifact with a table of the receipts, opens it beside the Chat, and asks you to review it before it opens the website.
- [ ] When the Agent first opens the expense website, confirm the Chat asks "Let Agents in this Project use <website>?" in plain words, with no tool names. Choose Allow acting.
- [ ] Confirm the Agent asks you before it submits the report.
- [ ] Start a new Chat in the same Project and confirm it uses the expense website without asking. In Settings → Browser → Website access, change the grant to Reading, confirm the next form fill asks again, then revoke it.

## 10. Guided setup

Run on a macOS computer and on a Windows computer that have no Agent installed, with Stampede Work installed.

- [ ] With no Project open, the first screen reads "Open a folder to start", and Open Project lists the folders in Documents.
- [ ] Open a Project. Its Launchpad shows "Set up an Agent to start a Chat" with Claude Code and Codex first, each "Not installed", and More Agents lists the other three.
- [ ] Click Install for Claude Code. A Terminal Tab runs Anthropic's installer and closes itself when it succeeds; the card then shows Claude Code "Not signed in".
- [ ] Click Sign in for Claude Code. A Terminal Tab runs `claude auth login`; finish sign-in in the browser. The Tab closes itself, and the Launchpad shows the Claude Code Rig with "Add another Agent". Start a Chat with it.
- [ ] From Add another Agent (Settings → Agents), install Codex and sign in to it the same way, through `codex login`. Each Terminal Tab closes itself on success.
- [ ] Cancel a sign-in in the browser. The Terminal Tab stays open and says the Agent is not signed in yet; Enter closes it.
- [ ] No Stampede file holds a token or password from either sign-in.
- [ ] On the Mac, without the Command Line Tools (`xcode-select -p` fails), open a plain folder, start a Chat, and have it edit a file. No dialog asks to install the command line developer tools, and the Sidebar shows no Git.

## 11. Desktop app

Build and install the platform bundle from `app/README.md`. Use a fresh OS
user or a disposable Host configuration and storage; do not overwrite a
working Host. Enable notifications in Settings and allow them in the browser. Repeat the entire
checklist on both platforms.

| Check | macOS | Windows |
| --- | --- | --- |
| Install from the DMG or NSIS installer and launch normally, without a Terminal or Stampede account. | [ ] | [ ] |
| First start creates a Work Host; an explicitly set Edition survives a later start. | [ ] | [ ] |
| Start a Chat; close the window and verify the Chat keeps running. | [ ] | [ ] |
| Stop the service. Open Stampede starts the service again. Restart it and check that the address stays the same. Quit the tray and check that the Host, Chats and Terminals keep running. | [ ] | [ ] |
| Launch Stampede Work twice. Check for one tray icon and one Host. Toggle Start tray at login. The service starts on login with either choice. | [ ] | [ ] |
| Hide the window while a Chat works. Click its browser notification and verify it opens the right Chat. Repeat for a different Chat while the window is open, and confirm no notification for the Chat being shown. | [ ] | [ ] |
| Start with a CLI-installed Host on a custom port; the app attaches without changing its Edition and Quit leaves it running. | [ ] | [ ] |
| Apply an Update in Settings → General. Verify the service and tray relaunch together and a stopped tray stays stopped. | [ ] | [ ] |
| Install either Edition via the CLI with and without `--no-tray`. Verify uninstall removes the login entry. | [ ] | [ ] |
| Occupy port 4580 with a non-Stampede server; the app opens its own Host on another loopback port and leaves the other server alone. | [ ] | [ ] |
| Check the install prompt in Chrome. Dismiss it and reopen from the tray. Install via Chrome’s menu, rename the app, then check Open Stampede launches that app. Uninstall it and check the browser fallback. | [ ] | [ ] |
| Install the MSIX, launch from Start, verify Work, browser fallback, PWA reopening and notifications. Check that only Agent updates are offered. | n/a | [ ] |
| In the MSIX, verify Settings → General → Report content opens a dialog with links to OpenAI, Anthropic and the Stampede developer. Verify a CLI install omits the row. | n/a | [ ] |
| Stop, start and restart the Store Host from the tray. Quit the tray and verify the Host remains available. Test sign-in with the tray enabled and disabled, then disable Stampede Work in Startup Apps and verify neither starts. | n/a | [ ] |
| Check Agent authentication, tool installation, Project edits and visibility from an external shell under MSIX redirection. Upgrade and verify settings, Projects and the PWA URL survive. Uninstall and check Startup Apps, processes and tasks. Verify a separate CLI install and Project files are unaffected. | n/a | [ ] |
| With Chrome absent, check Edge, Brave, Vivaldi, Chromium and the default browser in turn. Check the Chrome recommendation is dismissible. | [ ] | [ ] |
| Inspect the web client in light and dark themes, at desktop and phone widths and in a Split. | [ ] | [ ] |
