# Documentation `rustok-channel`

`rustok-channel` is an experimental core module that introduces platform-level
channel context for delivery surfaces and channel-aware runtime resolution.

## Purpose

- publish the canonical runtime entry type `ChannelModule`;
- keep channel resolution logic inside the module, not in `apps/server`;
- provide the platform with a unified channel-aware contract for host runtime and domain consumers.

## Scope

- storage for `channels`, `channel_targets`, `channel_oauth_apps`;
- storage for `channel_resolution_policy_sets` and `channel_resolution_policy_rules`;
- domain-owned resolution layer: `RequestFacts`, `ResolutionDecision`, `ResolutionTraceStep`, `ChannelResolver`;
- tenant-scoped typed resolution policies and explicit default channel semantics;
- canonical resolution order `explicit selectors -> built-in host slice -> typed policies -> explicit default -> unresolved`, where the built-in host fast-path remains a separate compatible layer before policy-only evaluation;
- owner-owned REST/control-plane DTOs and policy payload mapping helpers in `crates/modules/rustok-channel/src/dto/mod.rs`;
  `apps/server` imports those contracts and only handles RBAC, tenant checks, OAuth-app lookup and Axum routing;
- module-owned Leptos admin UI package `rustok-channel-admin` with operator flow for policy authoring/edit/reorder/enable-disable and build-profile-selected native `#[server]` + REST secondary path transport parity;
- FBA provider boundary `ChannelReadPort` / `channel.read_projection` for channel/default/host-target read projections, where `npm run verify:channel:fba` without compilation locks registry, static matrix and no-compile executable runtime fallback smoke (`embedded_native`, `rest_compatibility`, `unresolved_context`);
- source-locked proof points for `rustok-pages`, `rustok-blog`, `rustok-commerce` and `rustok-forum`, where `npm run verify:channel:proof-points` holds the usage of resolved host `ChannelContext`, active Channel identity, metadata `channelSlugs`/`forum_topic_channel_access` visibility, commerce channel snapshot without a second sales-channel domain and forum SEO/read-path channel filtering.

## Integration

- used by `apps/server` as a mandatory `Core` module and as a runtime composition root;
- `/api/channels/*` remains a server-mounted HTTP adapter, but request/response shape and rule-payload normalization belong to `rustok-channel`;
- publishes a shared host contract through `rustok-api` (`ChannelContext`, request-level metadata, `resolution_trace`); when a host target resolves a channel, `target_type/target_value` represent the concrete matched target.
- uses host-selected `rustok-auth-ports` as the source of truth for OAuth application references and directory reads; no direct Auth runtime or private SQL in Channel;
- already serves as a runtime proof point for `rustok-pages`, `rustok-blog`, `rustok-commerce` and `rustok-forum`, with their source/docs synchronization locked by `npm run verify:channel:proof-points`.

## Homepage administration reads

The Pages homepage directory, assignment workspace and Web-routing workspace use the selected
[`ChannelHomepageAdminReadPort`](../ports/src/homepage_admin.rs), with bounded
portable identity/assignment projections from a single Channel read snapshot.
Pages admits the operator and the locale/section cohort; Channel proves active
channel and exact target attachment, resolves assignments and revision, and
never exposes its stored profile. The Web-routing and assignment write commands have separate owner boundaries.

## Verification

- `cargo xtask module validate channel`
- `cargo xtask module test channel`
- targeted server middleware tests for resolution order and explicit default semantics
- `npm run verify:channel:fba` for no-compile FBA registry/static-matrix/runtime-fallback-smoke guardrail
- `npm run verify:channel:resolution-contract` for no-compile guardrail of resolution order and built-in host fast-path decision
- `npm run verify:channel:proof-points` for no-compile guardrail of current channel-aware proof points in `rustok-pages`, `rustok-blog`, `rustok-commerce` and `rustok-forum`

The ignored PostgreSQL lifecycle and standalone Index identity scenarios
require the explicit disposable `RUSTOK_MIGRATION_SMOKE_ADMIN_URL`. All five
database scopes now use the shared exclusive fixture supervisor. Concurrent
lifecycle contenders are abort-on-drop tasks; the standalone service is
registered before readiness polling. The scoped Test utilities CI runs the
task-cancellation check, three small actual PostgreSQL owner cases, the
SQLite translation case, and type-checks the standalone service target.
The large combined lifecycle and live standalone runtime remain manual.

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Manifest layer contract](../../../../docs/modules/manifest.md)

## Delivery language reads

`ChannelLocalePolicyPort::read_resolved_locale_policy` takes a trusted Channel
already resolved for this HTTP request. The native adapter checks the read
claim and tenant scope, then projects the admitted settings. Other adapters
default to an owner read. WebSocket leases and editing still read current
owner state. `replace_publication_locale_policy` changes only publication
settings within the site languages supplied by `rustok_api::LocalePolicyPort`.
The host verifies project identity. Channel validates its subset and retains
the existing default-only behavior for an empty legacy language list.
