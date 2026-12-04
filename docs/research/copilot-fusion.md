# Copilot Fusion in Stampede

Researched 2026-12-04. **Supported in principle by our existing SDK; no new Agent needed.** Live availability remains unverified on this Host.

## Upstream contract

GitHub's [Fusion documentation](https://docs.github.com/en/copilot/concepts/models/copilot-fusion) describes Standard (single-model routing), High and Max (potentially multi-model orchestration). Copilot itself handles routing, model calls and billing. Fusion operates separately from Subagents; discarded drafts do not automatically undo changes they made. Its availability depends on the account's subscription and policies.

The [CLI guide](https://docs.github.com/en/copilot/how-tos/copilot-cli/use-copilot-cli/choose-a-model) documents `--model fusion --fusion-tier standard|high|max`. The [SDK Rust README](https://github.com/microsoft/copilot-sdk/blob/main/rust/README.md#auto-routing-tiers) and [session contract](https://github.com/microsoft/copilot-sdk/blob/main/docs/features/session-persistence.md#copilot-fusion-names) expose the same selector over RPC:

- Create/resume: `with_model("fusion").with_github(|group| group.with_capi(CapiSessionOptions::new().with_fusion_tier(FusionTier::High)))`.
- Switch: `session.set_model("fusion", Some(SetModelOptions::default().with_fusion_tier(FusionTier::High)))`; change tier independently via `session.set_fusion_tier(...)`.
- Fusion is an alias for `auto` plus a routing preference, not a separately reported model ID. Current built-in alias bindings are Standard → `balance`, High → `hydrafusion`, Max → `hydrafusion-max`; the runtime owns these bindings. Do not hard-code these IDs for catalog discovery.

### Discovery and lifecycle

Use the full `session.model.list` or `models.list` result, not just its model array. For Fusion, filter `auto.tiers` to descriptors with a `fusionTier`, `status.enabled` and no explicit `status.pickerVisible: false`. Multiple descriptors can represent one tier; an enabled descriptor does not guarantee the corresponding named alias resolves to it. Pass an exact advertised descriptor ID as `autoTier` with model `auto` when selecting that descriptor. Rust accepts extensible IDs through `AutoTier::Custom`. Missing metadata means no discoverable tiers; avoid synthesizing them or forcing feature flags.

Prefer catalog metadata to recover tier names from committed `autoTier`; current SDK also returns `fusionTier` on `model.getCurrent` once metadata is available. A requested switch remains pending until a successful later Auto turn. `model.getCurrent` distinguishes committed, pending and activating preferences; `session.model_change` confirms activation, while `session.auto_tier_switch_failed` leaves the preceding preference effective. Cold resume restores the saved committed preference unless explicitly overridden. See [SDK persistence and discovery](https://github.com/microsoft/copilot-sdk/blob/main/docs/features/session-persistence.md#auto-tier-persistence).

## Version and runtime evidence

- Stampede already pins `copilot-sdk = 2.0.3` with default features disabled ([Cargo.toml](../../crates/stampede/Cargo.toml)). The locally installed crate source confirms the Fusion setters, account catalog types, current Fusion metadata and switch results. See [published crate source](https://docs.rs/crate/copilot-sdk/2.0.3/source/src/types.rs), [session API](https://docs.rs/crate/copilot-sdk/2.0.3/source/src/session.rs), [generated catalog and current model types](https://docs.rs/crate/copilot-sdk/2.0.3/source/src/generated/api_domain_shared.rs).
- The SDK release's [CLI version pin](https://docs.rs/crate/copilot-sdk/2.0.3/source/cli-version.txt) and this Host's installed CLI both identify version 1.0.116. This Host's `copilot --help` lists `--auto-tier <preference>` (exact advertised ID), not the documented `--fusion-tier` flag. Use RPC for Chats; retain the installed CLI's advertised-ID spelling for headless invocations.
- Read-only probe of `copilot --server --stdio`: connection negotiated protocol 4; `auth.getStatus` returned unauthenticated and `models.list` rejected the call. No inference or account changes were made. Actual tier entitlement and execution are not confirmed. The supported SDK and catalog contract are stronger evidence than relying on a release number or assuming all accounts expose Fusion.

## Stampede implications

- [Copilot adapter](../../crates/stampede/src/chats/copilot.rs): `models()` currently discards the catalog's `auto` section. Expose available Fusion choices through existing Model/Effort controls, backed by routing IDs rather than reasoning-effort values.
- Rig options, new Chats, resume and live model/effort changes need the same translation. Current `options()`, `open_session()` and `run()` forward the effort as reasoning effort; this is not the Fusion API. Keep the routing preference and underlying model reasoning effort distinct at the provider boundary.
- `fetch_metadata()` reads the catalog and current model concurrently, potentially missing catalog-dependent Fusion metadata. Resolve the selected tier against the returned catalog. Handle success/failure events without replacing a Fusion selection with bare `auto`, regressing a pending selection or replaying old settings over the current one.
- [Rig headless invocation](../../crates/stampede/src/rigs.rs) currently uses `--model` and `--reasoning-effort` for Copilot. Translate the Fusion routing tier there too (the installed CLI offers `--model auto --auto-tier <advertised ID>`).
- No changes to Ticket orchestration or Subagent dispatch are needed. Check the existing usage reading (session-wide metrics) and permission handling with a real Fusion turn after sign-in.

Acceptance: available tiers appear in Rig and Chat options, hidden/unavailable tiers do not; a saved Fusion Rig creates a Chat with the requested provider preference; live switches preserve pending/effective distinction and report rejection; a resumed Chat identifies its actual preference. Older catalogs without routing metadata retain the existing model picker. Verify headless Rig tasks and a real authenticated Fusion Chat as well as the fake provider regression.
