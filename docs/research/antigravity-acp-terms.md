# Driving `agy acp` under Antigravity's terms

Originally researched 2026-11-19; revised 2026-12-01. Recommendation: **supported.** Google's current Additional Terms and FAQ expressly permit third-party integrations that invoke the official, unmodified Antigravity harness through its supported interfaces. The earlier restriction to human-initiated turns under personal sign-in no longer reflects Google's published terms.

## Governing terms (verified 2026-12-01)

[Antigravity Additional Terms, §6](https://antigravity.google/terms/) now permits:

- A third-party UI driving Antigravity through ACP.
- Another Agent or harness invoking Antigravity as a tool or Subagent.
- Headless CLI use and supported extensions, including MCP, custom agents, skills, hooks, rules, plugins and prompt extensions.

It still forbids using Antigravity credentials or subscription benefits directly outside its own runtime; modifying or circumventing that runtime; turning Antigravity into a raw model proxy for another inference or agent loop; or pooling, sharing or reselling individual entitlements. Violations may suspend Antigravity access, with an appeal process, without affecting the rest of the user's Google account. The live page does not specify an effective date for the revision.

The revised [FAQ](https://antigravity.google/docs/faq#can-i-use-antigravity-cli-headless-mode-from-another-harness-or-share-accounts) independently confirms that third-party harnesses may call `agy -p` as a tool or Subagent. It recommends Gemini API keys or Gemini Enterprise Agent Platform when connecting to models directly, rather than invoking Antigravity as an Agent.

The [Google Terms of Service](https://policies.google.com/terms) (effective 2026-07-30), [Google Privacy Policy](https://policies.google.com/privacy), and applicable service terms still apply. The Additional Terms §4 makes users responsible for their Agents' actions, access and supervision in production. §5 describes Google's use of interaction data and opt-out settings; §8 makes selected third-party models subject to their model providers' terms.

## Stampede implications (inference)

- **Chats:** Stampede drives the user-installed `agy acp` over subprocess JSON-RPC (`stdin`/`stdout`), as documented for editor integrations ([ACP guide](https://antigravity.google/docs/cli/acp/), [other editors](https://antigravity.google/docs/ide/extensions/acp)).
- **Delegation:** Antigravity is a supported target for `delegate_to_rig`, and new Antigravity Rigs have delegation enabled by default while saved Rigs keep their configured tool settings. Both the calling Agent and the delegated Chat run their own unmodified harnesses rather than sharing credentials or proxying raw inference.
- **Runs and Reviews:** §6 imposes no per-prompt human approval or API-key-only requirement. Running Antigravity Chats for Tickets, Reviewers and a Remediator fits the published permissions, subject to the user's entitlement and service limits; Stampede does not circumvent limits or rotate accounts.
- **Commit drafting:** Stampede drafts commit messages with Antigravity via headless `stream-json` mode ([headless guide](https://antigravity.google/docs/cli/headless/)) in an isolated temporary directory, passing `--disable-slash-commands` and per-session `--settings` with `agentMode: ""`, `toolPermission: "strict"`, and `permissions.deny` across all tool categories so it cannot run tools or load repository instructions.
- **Forks and session history:** Stampede uses supported ACP methods for native history and leaves Antigravity in control of its system identity. Native Chat forking remains unsupported until `agy acp` exposes a session fork method.
- **Usage:** Stampede reads limits via `agy -p /quota` rather than calling Google's quota endpoints directly or reading stored credentials, sends accurate `clientInfo`, and identifies the Agent as Google Antigravity.
- **Cloud Hosts:** [Google's authentication guide](https://antigravity.google/docs/install?tab=cli) documents OAuth sign-in on remote SSH Hosts and API-key authentication for headless or CI environments. Each Host authenticates through the official runtime rather than copying cached OAuth tokens or pooling accounts.

## Authentication caveats

The terms' preamble directs Gemini Enterprise, relevant Workspace subscriptions and business API-key customers to their administrator's accepted terms instead. The [Workspace documentation](https://antigravity.google/docs/workspace) describes Starter Quota for Workspace users who sign in with Google. Do not assume such users are governed solely by consumer terms.

When intentionally selecting API-key authentication, use the documented `modelProvider: "gemini"` setting as well as `GEMINI_API_KEY`; the variable alone does not select that provider ([authentication guide](https://antigravity.google/docs/install?tab=cli)). ACP clients can explicitly select an authentication method before opening a session ([Google CLI issue #1542](https://github.com/google-antigravity/antigravity-cli/issues/1542#issuecomment-6941368658)). The [Gemini API Additional Terms](https://ai.google.dev/gemini-api/terms) govern direct API use.

## Historical context (superseded)

The 2026-11-19 research was based on the earlier §6 prohibition on using third-party software to access the service. There was no explicit carve-out for ACP, much less automated calls from other harnesses. Archived [December 2025](https://web.archive.org/web/20251210063438/https://antigravity.google/terms) and [February 2026](https://web.archive.org/web/20260228143750/https://antigravity.google/terms) versions trace the appearance of that clause.

In November, [CLI issue #1493](https://github.com/google-antigravity/antigravity-cli/issues/1493#issuecomment-6814901159) and [#1505](https://github.com/google-antigravity/antigravity-cli/issues/1505#issuecomment-6814941004) distinguished interactive ACP use from automated orchestration. [Google staff](https://discuss.ai.google.dev/t/187241/2) also discouraged wrapping the CLI in a third-party coding agent under consumer sign-in. These statements explained the original restrictions, but they predate and are superseded by the explicit permission in the current terms and FAQ.

The previous analysis is preserved in this file's git history.
