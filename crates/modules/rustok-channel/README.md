# rustok-channel

`rustok-channel` is an experimental core module that introduces a platform-level channel context for external delivery surfaces such as websites, applications, API clients, embedded targets, and other entry points.

## Known Limitations / Pending Implementation

- The standalone Channel service serves identity snapshots to the
  [standalone Product convergence worker](../rustok-product/README.md#standalone-channel-convergence).
  Channel catalog reads, commands and host resolution use the embedded profile.
- The Product downstream saved-selector read bounds the selected provider call by the caller's deadline and rejects contradictory active/status projections. It completes/validates Channel ID/slug through
  `ChannelReadPort::read_selected_channel` without page/default fallback. Its new regression
  sources and selected syntax checks are not Rust, database, cancellation or mounted/remote
  execution evidence. See the [owner plan](docs/implementation-plan.md#selected-commerce-channel-reads-2026-10-30-source-work).
  This does not certify the pre-existing cache/routing flows or promote their readiness.

- Channel names can be authored in the admin's effective locale. The Translation
  workbench exposes these names through the Channel-owned target
  `channel/control_plane_copy`; runtime verification is still pending.


## Purpose

`rustok-channel` owns the canonical channel model and resolution pipeline for RusToK delivery surfaces **within an already admitted tenant**.

[Tenant](../rustok-tenant/README.md) owns the isolated multi-user workspace,
identity and activation. Channel owns its independent language set, default
and fallback under the [accepted language ADR](../../../DECISIONS/2027-01-01-channel-owned-language-policy.md).
The native policy owner now persists explicit configurations and replaces
them by revision without Tenant language admission. Inheritance is removed;
existing rows require the owner materialization migration. HTTP and WebSocket delivery now select Channel before language-policy
admission. Independent authoring and remaining application bindings still
need cutover. A Channel is not a tenant, user
membership, authorization principal or deployment boundary. The host admits
the tenant first, resolves tenant-scoped authentication and only then resolves
a Channel. Channel selectors (including target hosts) cannot establish or
switch the tenant, and a missing Channel does not invalidate a valid tenant.
The two modules have separate runtime contracts and storage; the Channel's
tenant foreign keys preserve the existing isolated namespace. Independent name inventory no longer queries the namespace's recorded
Tenant default locale. The host rejects
Channel headers configured as Tenant header selectors and clears pre-existing
Channel context before resolving a request. The host also rejects Auth
admission or Auth context from a different tenant before deriving OAuth routing
facts. Channel does not resolve credentials, issue tokens, manage tenant
membership, or own the tenant lifecycle. Multiple sales/delivery channels can
coexist in a single-tenant installation without any additional tenant setup.
The existing tenant UUID is a platform storage namespace, not a Channel
domain dependency or a requirement to configure multi-user mode. Channel's
target, module-binding, OAuth-binding and rule mutations receive the namespace
already admitted by their caller. The owner locks that exact parent in the
write transaction and never re-discovers its namespace from a mutable ID.
Legacy unscoped methods are for trusted internal compatibility only. Missing
and foreign rule action IDs are indistinguishable.

## Responsibilities

- Store the canonical `Channel` entity for platform-level delivery context.
- Track channel targets such as web domains, mobile apps, API clients, embedded surfaces, or external bindings.
- Bind platform modules to a channel in a lightweight, explicit way.
- Link channels to existing OAuth applications without introducing a second token subsystem.
- Provide a thin service layer for creating and querying experimental channel data.
- Back the shared request-level `ChannelContext` used by host transport layers.
- Own the domain resolution pipeline (`RequestFacts -> ResolutionDecision`) that host middleware applies.
- Own the durable database generation used to recover channel-resolution caches across serving replicas.
- Own a positive monotonic `channels.index_revision` storage column and retained `channel_index_tombstones`. Every Channel update advances the live revision exactly once; hard deletion retains an exact source version strictly above the final live row. These values remain storage-internal and are not exposed through Channel DTOs or the SeaORM write model.
- Own tenant-scoped `channel_index_identity_generations` for cross-owner Index relation freshness. This generation advances transactionally only when Channel identity resolution can change: insert, delete, id movement, tenant movement, or canonical slug change. `is_active`, targets, OAuth bindings, and resolution-policy changes do not advance this identity watermark. Restricted Index identity lookup and the generation trigger use the same Rust-compatible Unicode edge trim and ASCII-only lowercase, with byte-exact SQL comparison. Migration 000020 advances existing live-tenant generations to invalidate witnesses computed by the former SQL predicate. Drain old embedded/standalone identity providers and Product relation writers before applying the migration; restart with the matching release so old providers cannot issue witnesses under the new generation.
- Publish the neutral `ChannelRuntimeSelected` marker and the owner-defined
  `rustok_channel_ports::postgres_projection` read contracts for replay, live revision
  admission, and tenant-scoped identity resolution. Channel has no Rust
  dependency on Index. Distribution maps the owner projections into Index mutations.
- Expose `ChannelIndexIdentityReadPort` for the Channel generation and selected
  UUIDs in one PostgreSQL observation. The embedded Product resolver uses the
  same query inside its shared transaction.
- The selected `rustok-distribution` bridge publishes the non-localized `rustok-channel::sales_channel@1` schema and one bounded source. Replay enumeration uses stable `channel_id` ordering and returns live upserts or retained hard-delete mutations from the same source identity; `index_revision` is used only as generic mutation `source_version`. The canonical Product graph separately consumes the tenant identity generation as a freshness watermark for Product-to-SalesChannel resolution.
- Ship the module-owned Leptos admin UI package for channel management.
- Expose `ChannelReadPort` / `channel.read_projection` as the FBA provider boundary for channel/default/host-target read projections, with nonzero read deadlines capped at 30 seconds and validation of channel, child, and optional translation identities. Full-detail reads are internal host-admitted projections, not public directories. No-compile executable fallback smoke evidence remains until executable runtime smoke is available.

## Scope

This crate intentionally ships a minimal v0 model:

- `channels`
- `channel_index_tombstones` as storage-internal replay identity state
- `channel_index_identity_generations` as tenant-scoped Product/SalesChannel relation freshness state
- `channel_targets`
- `retired_channel_module_bindings` (immutable historical archive, not runtime storage)
- `channel_oauth_apps`

Current v0 wiring also includes:

- server-side channel resolution middleware now delegates to the domain-owned pipeline `explicit selectors -> built-in host slice -> typed policies -> explicit default -> unresolved`, where `explicit default` means the tenant's explicit default channel and the built-in host fast-path intentionally remains a compatibility/performance layer before policy-only evaluation; runtime keeps active-only resolution semantics across all selectors plus typed `resolution_source + resolution_trace` diagnostics,


- the first typed domain resolution seam for the final architecture: `RequestFacts`, `ResolutionDecision`, `ResolutionTraceStep`, and a `ChannelResolver` that keeps precedence inside `rustok-channel`,
- persisted tenant-scoped typed resolution policies via `channel_resolution_policy_sets` and `channel_resolution_policy_rules`, with versioned JSON definitions, action-channel foreign keys, and deterministic rule order by `priority`,
- database-enforced active default channels on PostgreSQL and SQLite, and tenant-scoped target references on both backends (composite FK on PostgreSQL, equivalent insert/update guards on SQLite); the additive migration refuses existing inconsistent rows rather than silently changing routing,
- a trigger-backed `channel_resolution_invalidation_state` generation that advances in the same database transaction as mutations to channel, target, binding, OAuth-app binding, policy-set, and policy-rule tables; the server uses local/Redis publication as a fast path and periodically reconciles the persisted generation to recover missed delivery. Migration `000019` makes every covered mutation fail if its generation row is missing, negative or exhausted (also non-integer on SQLite), rather than committing an unversioned routing change. It retains the existing baseline and never silently repairs or resets it,
- the first live typed predicate set for policies: `HostEquals`, `HostSuffix`, `OAuthAppEquals`, `SurfaceIs`, and `LocaleEquals`,
- `web_domain` targets now use shared canonical normalization/validation (`scheme/path/port` trimming, lowercase, strict host validation), and host lookup reuses the same semantics as storage,
- a thin REST bootstrap/write surface in `apps/server`, now including policy-set/rule authoring, extended rule update patches (priority/is_active/action/predicates), rule reorder endpoints, and runtime trace diagnostics in channel bootstrap,
- `rustok-channel-admin` for Leptos admin composition, now including policy-set activation plus policy-rule authoring/edit/removal/reorder/enable-disable flows with build-profile-selected native `#[server]` transport and REST secondary path parity,
- live proof points in `rustok-pages`, `rustok-blog`, `rustok-commerce`, and `rustok-forum`, where public read-path admission uses the resolved host `ChannelContext` and active Channel identity; pages/blog exercise metadata-based publication-level `channelSlugs` allowlists, commerce preserves channel snapshot through storefront cart/order/pricing flows without a second sales-channel domain, and forum locks topic/reply/SEO visibility through `forum_topic_channel_access` plus request channel slug filtering.

Previously validated baseline:

- `cargo check -p rustok-channel`
- `cargo test -p rustok-channel --lib`
- `cargo check -p rustok-admin`
- `cargo check -p rustok-server`
- `cargo test -p rustok-api --lib`
- `cargo test -p rustok-server middleware::channel::tests --lib`
- `cargo test -p rustok-server registry_dependencies_match_runtime_contract --lib`
- `cargo test -p rustok-server registry_module_readmes_define_interactions_section --lib`
- `npm run verify:channel:fba` (no-compile provider registry, static matrix, and no-compile executable runtime fallback smoke gate)
- `npm run verify:channel:resolution-contract` (no-compile resolution order and built-in host fast-path decision gate)
- `npm run verify:channel:proof-points` (no-compile pages/blog/commerce/forum proof-point source/docs sync gate)

The new durable-generation path remains source-complete until the current permanent cache workflow and multi-replica failure-recovery scenarios pass on the same revision. The SalesChannel Index revision/tombstone/identity-generation paths likewise remain source-complete until owner execution admits delete/recreate, identity-movement, freshness, and replay evidence.

It does not yet provide:

- a full omnichannel orchestration model,
- channel-owned access token issuance,
- storefront UI,
- GraphQL transport adapters.

ID and slug lookups scope the base row to the request tenant before reading
localized names, targets, or bindings. An out-of-tenant ID is indistinguishable
from a missing ID; unavailable explicit selections and policy targets continue
through the original resolution order. Inactive candidates are not hydrated
unless the read explicitly includes them. Channel storage rejects NUL characters
in slugs, names, target values, binding roles and JSON settings (including nested
keys and strings) before DML, preserving PostgreSQL/SQLite parity. HTTP channel
selectors containing a decoded NUL are rejected as malformed; owner slug
lookups do not pass invalid selectors to SQL. The Channel read port uses the
owner's slug normalizer for supplied slug selectors and validates returned
selected identities against the same storage bounds (including NUL and the
100-character limit). Invalid inputs fail before provider dispatch; malformed
provider identities fail as invariant violations, never as a global scope.
Regression sources are present; execution remains pending.

Uncached request resolution, individual channel and policy reads, paginated
catalog reads and the owner admin catalog all read one committed snapshot.
The page count, rows, hydrated children, name revisions and selector options
therefore cannot combine different commits. Module availability reads the
channel status and binding in one SQL observation, through the same owner
query for the public port and direct callers. Slug normalization matches the
binding writer. Missing bindings retain existing domain availability semantics;
this is not the Modules effective-policy decision. Selector precedence, channel status, localized names
and bindings cannot mix data from opposite sides of a concurrent commit.
An in-flight read can finish against the old snapshot; cache generation
checks and cross-replica reconciliation still govern cache freshness.

The host cache partitions decisions by all admitted request facts. Valid host
aliases share a canonical key; rejected hosts are keyed separately by their
exact input because the resolution trace reports it. When a non-host route
has no primary target, ties in target creation time are resolved by ID.

Target and binding mutations share the tenant lifecycle transaction with
channel deletion. PostgreSQL first pins the tenant tuple with KEY SHARE
against parent deletion, then takes the tenant lifecycle advisory lock and
locks the Channel parent and edited target before changing the primary pointer.
Ordinary Channel/policy name writes and Translation apply use the same outer
tenant admission before their resource, generation and journal locks. SQLite
reserves the writer before the first transaction read. If channel deletion wins,
a queued target write reports the missing channel; a duplicate target claim
rolls back any primary demotion. Web hosts are tenant-exclusive; non-web
targets have unique (channel, type, value) identities. Trimmed non-web
identifiers remain case-sensitive and may repeat across channels.
Migration 000018 refuses existing duplicates instead of deleting settings. An unchanged target patch preserves the row
and durable generation, and an already-primary target needs no demotion write.
Explicit default selection reads its localized response in the lifecycle
transaction before commit. A failed projection rolls back both default flags
and their invalidation and event effects; no post-commit read can substitute
another command's result. A new or updated OAuth binding requires an
active app in the channel's tenant. The owner checks that FK parent inside
the write transaction. An absent, inactive or foreign app is treated as not
found. PostgreSQL acquires the Auth app's shared row lock with NOWAIT: a busy
Auth parent returns a retryable Channel write conflict rather than waiting
while holding Channel lifecycle/resource locks. The same admission applies to
OAuth predicates in policy creation and re-enablement. Retry the entire
command, not the failed SQL statement. Unbinding remains available even after
app deactivation. Hard Channel deletion pins existing bound OAuth parents in
UUID order using PostgreSQL KEY SHARE NOWAIT before its first cascading write.
Individual OAuth unbinding uses the same admission on only its selected app,
before locking the binding row. Neither operation requires active OAuth apps
or deletes Auth-owned data. A pending Auth parent deletion or key update returns
a retryable conflict without changing the default, generation or bindings. After Auth commits, retry the
whole Channel command. The PostgreSQL contention regression is authored but
not executed. These fences protect the named owner write paths; they do not
certify all cross-owner cascade orders. Migration 000021 additionally enforces
same-tenant OAuth binding identity at the database boundary: PostgreSQL uses a
storage-only derived tenant and composite foreign keys to both owners; SQLite
uses child and parent key guards. Both retain existing delete cascades and allow
inactive-app unbinding. Existing cross-tenant rows cause a transactional migration
failure, not silent removal. The Auth cascade has an index on its binding lookup.
Drain Channel and Auth writers before migration; PostgreSQL admission uses NOWAIT.
The new PostgreSQL and SQLite regression sources are not yet executed.
Embedded Pricing authoring uses the Channel-owned write-identity admission
seam: PostgreSQL rechecks the observed tenant/UUID/slug and pins both parent
identities with KEY SHARE NOWAIT until the consumer transaction settles.
The read-only identity resolver remains nonlocking. This is not a permanent
reference-retention policy; later Channel deletion is still permitted.
Target create/update requests may supply the observed target state and primary
identity. A stale target edit or promotion returns a conflict before DML;
non-primary edits do not require an unchanged primary. Requests without the
precondition retain their prior behavior. Admin target and binding removals
also compare the observed state under the same write fence. REST uses a
required JSON POST to the resource's `/remove` action; the legacy DELETE
remains unconditional and is not a fallback for the admin command.

Binding writes accept optional observed-state preconditions: missing for a
create-only operation, or existing binding ID and exact state for an edit.
The owner checks these inside the same lifecycle transaction before the
no-op/upsert decision. Stale observations return a conflict without advancing
the durable generation; delete/recreate changes the binding identity.
Legacy callers omitting the expectation retain the upsert contract.

## Interactions

- `apps/server` registers the module as a core module, starts the supervised channel-cache invalidation runtime, and exposes its terminal state through critical runtime guardrails.
- `apps/server` resolves the active channel and exposes the thin transport surface, while the module keeps domain logic and durable generation ownership locally.
- `rustok-cache` supplies bounded invalidation transport; Redis PubSub is an acceleration path rather than the durable source of truth.
  A newer notification disables cache eligibility before waiting for the
  reconciliation mutex; an older in-flight observation cannot restore it.
  It is reconciled with the owner before the listener can serve cached results
  again. The best-effort generation read after a committed mutation uses the
  same bounded timeout as the reconciler; periodic reconciliation recovers
  missed publication. After readiness loss, recovery clears previously
  cached decisions even if the durable generation number is unchanged.
  A hung reconciliation cannot keep the cache eligible indefinitely: the
  last successful database observation expires independently of the workers.
- `rustok-api` hosts the shared `ChannelContext` and request-level contracts.
- `rustok-auth` remains the source of truth for OAuth applications and tokens.
- `rustok-distribution` consumes the neutral selection marker and Channel-owned live/tombstone/identity-generation table contracts to publish generic SalesChannel Index capabilities and Product-to-SalesChannel freshness composition; Index core and server remain Channel-agnostic.
- Domain modules may gradually become channel-aware by reading channel context or channel bindings.
- The Leptos admin UI lives in `crates/modules/rustok-channel/admin` and is mounted by `apps/admin` through manifest-driven wiring.

## Localized names

Channel and policy-set slugs are language-neutral identities. Display names are
owned by the tenant-scoped `channel_translations` and
`channel_resolution_policy_set_translations` tables. A create or rename writes
one locale in the same transaction as the owner change; the other translations
are unchanged. REST and native admin obtain that locale from the host, never
the request body. Name reads try the requested locale, the supplied presentation
fallback, then a deterministic available locale using the shared resolver.
Detached provisioning and name display use the neutral platform presentation
seed when no host locale is supplied. This does not grant publication.
Host-facing delivery reads use the admitted Channel snapshot; independent
admin presentation context still awaits the host-wide authoring cutover. If none are available
the read displays the stable slug. Runtime never uses storage-only `und` as a
locale fallback.

Before the cutover, the legacy columns did not record language. The migration
copies their text to `und` and removes the base columns. The existing
locale-neutral Sales Channel Index projection can retain legacy text until an
authored translation exists, without asserting a locale. Channel mutations still
advance the Index revision and resolution generation through the owner row.
The migration refuses a rollback that would discard authored translations.
The authenticated admin bootstrap exposes legacy text separately for the loaded
cards. Operators can copy it into a draft and explicitly save a translation;
ordinary reads still exclude it. Saving a translation does not modify the source.
The edit field displays only the exact request locale; a runtime fallback is
never prefilled into it. When no exact name exists, the editor distinguishes
the locale of the displayed fallback from a slug-only display; older read
payloads without provenance do not invent a source language.
Both admin transports submit the locale and exact name revision observed by the
form (or its explicit absence). Under the owner write lock, either a changed
effective locale or a changed exact row rejects a stale edit. The locale is a
precondition, never a request override. Older programmatic patches without this
optional precondition keep their existing behavior.
New Channel and policy set forms also display and assert the name language
before the first write. When the request language changes before submission,
the owner creates neither the resource nor its name. In the Channel form a
non-empty draft remains bound to its original site and locale until cleared.
Programmatic creates without the optional language assertion remain compatible.


When an exact editable name is missing and a name from another language is
shown, the editor can open Translation with this Channel resource already
entered. It does not choose a job, use the displayed fallback as an exact
source, or apply a translation. Slug-only displays and older payloads without
provenance do not offer the shortcut.

The Translation provider exposes `name` for two typed identities (channel and
resolution policy set). Exact source and target names live in the same owner
tables used by Channel admin. Missing exact sources, including legacy names
stored as `und`, cannot start work. The workflow requires tenant-wide
`settings:manage` on top of Translation permissions. Names are tenant-private
and manual-only; slugs, settings, predicates and routing bindings are excluded.
The owner checks resource and locale revisions under the normal write lock,
commits the locale, change cursor, index event (when enabled), and owner
operation receipt atomically. Each resource and inventory page enumerates both
owner kinds and reads its exact names or revisions in one committed snapshot.
Concurrent renames and deletions cannot mix page membership with a later name
or revision. Journal pages read their clock and changes in one snapshot and
reject missing positions instead of advancing an invalid cursor.
The provider uses the same durable cache invalidation as
an ordinary edit. Existing names are baselined by migration. The content-free
journal orders changes by commit within each tenant.


The server's durable cache registration survives cancelled startup and shutdown
handle extraction. During either gap, routing reads bypass the local cache;
only hosts that never registered the durable listener retain local-only caching.
Native policy-set deletion participates in the same post-mutation invalidation
as other Channel commands.

## Catalog and policy ordering

Paged owner catalog reads accept one-based pages of 1–250 channels and reject
offsets outside the signed 64-bit database range. Catalog reads sort by default
first, then creation timestamp and UUID. Policy rules are evaluated in ascending
priority, creation timestamp and UUID order, which also governs admin reads.

The native and REST admin bootstrap read independent 20-row pages of channel details
and policy sets. A selected channel or policy set outside its page is pinned once,
after the page rows, and excluded from pagination totals. Missing or foreign selections
are omitted. The rule editor receives a separate id/slug/name projection so that all
tenant channels remain selectable regardless of the visible catalog page.

Web-domain normalization accepts a single DNS root dot and an optional numeric
port in the unsigned 16-bit range; empty or out-of-range ports and empty domain
labels are rejected. Target writes, policy predicates and host lookup share
this validation.

Locale predicates use the platform runtime locale identity (including
script/region tags and canonical aliases), retaining the lowercase policy wire
representation. Storage-only `und` is not a runtime locale. Existing rules with
previously accepted but invalid runtime locale values remain visible for
operator repair; resolution explicitly rejects those rules in its trace and
continues to the next rule or default. New or edited definitions must pass
strict runtime locale validation. A locale edit preserves the exact observed
catalog text through both admin transports, so even noncanonical invalid
values can be repaired without weakening the stale-field check.

Policy rule commands and activation reject an unsupported policy schema version.
An active set containing rules with an unsupported schema fails resolution
rather than interpreting unknown routing semantics or silently choosing a
different channel. Operators can activate a supported replacement set.

The rule's action foreign key and typed JSON action must agree. Resolution
rejects inconsistent stored actions explicitly and continues through the
remaining rules. An operator can repair the rule by explicitly selecting its
target channel; a predicate-only edit cannot silently change the FK. The
action edit compares against the target ID shown by the catalog.

Rule predicates are a conjunction. An exact host and a host suffix may coexist
only when the exact host equals the suffix or is its subdomain on a label
boundary. A partial update preserves the relative order of existing predicate
kinds; new kinds are appended.

Policy-set activation and creation of an active set serialize per tenant.
The owner locks existing policy rows before any write, then demotes the old
set and promotes or inserts its replacement atomically. Activating the
already-active set is a no-op. Name edits advance the resolution generation
before taking the translation journal clock, without changing locale selection
or publication semantics.

The owner applies partial rule patches to the latest committed definition.
Each submitted field contains its observed and desired values. The owner
compares the observed value under lock: a stale field rejects the whole edit,
while changes to omitted fields are preserved. An unchanged patch does not
write the row, update its timestamp or advance the durable resolution generation.
Re-enabling a disabled rule validates the complete definition and its tenant
action identity, and rechecks any OAuth application for active, unrevoked
admission. Invalid legacy rules can still be disabled, and repaired and enabled
in one atomic patch. This does not require the target Channel to be active:
the resolver still skips inactive targets at runtime.
The database also enforces the shared tenant of every rule, its policy set
and its action channel. PostgreSQL uses composite foreign keys; SQLite
checks both child writes and parent key changes with triggers. Migration
000017 backfills the tenant from the policy set and refuses inconsistent
existing references rather than silently changing or removing a rule.
Rule creation, edits, removal and reorder share transaction admission with
channel deletion, which can remove rules through a cascade. Reorder takes the
observed order and proposed order. Both must list the same rules exactly once;
if the locked order no longer matches the observed order, the command returns a
conflict without changing priorities. This catches moves from another admin
even when the rule IDs have not changed.

## Entry points

- `ChannelModule`
- `ChannelRuntimeSelected`
- `ChannelResolver`
- `ChannelService`
- `read_resolution_invalidation_generation`
- `require_resolution_invalidation_generation_on`: holds the existing owner generation row stable in an effect transaction; PostgreSQL uses a shared row lock and SQLite reserves the writer. Stale or missing evidence denies. The server artifact HTTP path captures uncached channel resolution and uses this fence; this is not runtime-certified.
- `controllers::routes`

## Standalone Index identity service

Run `cargo run -p rustok-channel --features service --bin rustok-channel-service`.
Apply the Channel migrations to PostgreSQL before starting the service.

| Environment variable | Purpose |
|---|---|
| `RUSTOK_CHANNEL_DATABASE_URL` | Connection to the authoritative Channel PostgreSQL primary. |
| `RUSTOK_CHANNEL_SERVICE_BIND` | Listen address. Defaults to `127.0.0.1:7445`. |
| `RUSTOK_CHANNEL_SERVICE_TLS_CERT_PATH` and `RUSTOK_CHANNEL_SERVICE_TLS_KEY_PATH` | Server TLS identity. |
| `RUSTOK_CHANNEL_SERVICE_ALLOW_INSECURE_LOOPBACK` | Set to `true` for local plaintext tests. |
| `RUSTOK_CHANNEL_INDEX_IDENTITY_GRPC_BEARER_TOKEN` | Service credential for identity reads. |
| `RUSTOK_CHANNEL_INDEX_IDENTITY_TENANTS` | Comma-separated list of 1–128 distinct tenant UUIDs authorized by the credential. |

An empty tenant history returns generation zero and an empty identity set.
Live Channel identities without a generation are an invariant error. Tenant
identities remain at their last positive generation after deletion of the last
Channel. Restore the generation table together with the Channel data.

The [ports crate](ports/README.md) can build the gRPC client independently of
the Channel runtime. The PostgreSQL fixture requires a disposable
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` and runs with
`cargo test -p rustok-channel --features service --test index_identity_postgres -- --ignored`.

## Next Steps

- Execute the permanent cache workflow and multi-replica durable-generation recovery scenarios.
- Execute SalesChannel hard-delete, identity-reuse/movement, Product relation freshness, replay, reconciliation, and restart evidence before admitting an authoritative Index consumer.
- Channel identifies the delivery surface; content owners retain publication-level metadata allowlists and Module Manager/Tenant owns module eligibility.
- Revisit a dedicated relation model only if future domains need stronger DB-level querying, authoring UX, or semantics that request-time filtering can no longer cover cleanly.
- Decide later whether `target`, `connector`, and publishable credentials should become separate concepts.

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- [M7 SalesChannel Index source contract](../rustok-index/docs/m7-sales-channel-source.md)
- [M7 Product-SalesChannel Freshness Witness](../rustok-product/docs/index-sales-channel-relation-freshness.md)
- [Platform docs index](../../../docs/index.md)


### Public storefront homepage assignment

`ChannelHomepageReadPort` in `rustok-channel-ports` returns the page ID and
whether publication may fall back to the tenant language. The owner resolves the
exact active tenant/channel ID and slug, locale, slot and optional Web override.
A supplied Web domain must still be attached; an unknown or removed target
does not inherit shared or legacy homepage settings. All Web routing reads
reject stale or incomplete target identities, while channel-only reads and
currently attached non-Web targets inherit the Channel's routing.
Removing a target or changing its target kind retires its per-target homepage
and routing overrides within the same Channel transaction, bumps the profile
revision and publishes the resulting index revision when configured. Renaming
a domain while keeping the same Web target preserves its overrides for the
new domain, not the old one. Profile edits remove previously orphaned entries
before applying bounds. Shared/legacy assignments and unrelated settings
are preserved; the exact persisted settings are verified before publishing.
A tenant with inactive Channel records still has channels and does not qualify
for pre-channel settings. Pages owns publication and visibility checks.

Saved checkout uses the same `ActiveChannelSelectionPort` as other exact
identity reads. An explicitly persisted selector is never replaced with the
page or default Channel. The result binds tenant, UUID and canonical slug;
Commerce validates all three and separately consumes the effective module
policy, without holding a lock across checkout owner transactions.

### Retiring Channel module availability

Module Manager controls platform installation/activation. Tenant controls
tenant-local module availability. Channel identifies a delivery surface and
its frontend connections; it is not a second module control plane.

Apply both `m20261224_000024_retire_channel_module_bindings` and
`m20261224_000025_archive_channel_module_bindings` before starting the new
runtime. The first migration takes a write lock, refuses any explicit disable
or nonempty/invalid settings, and prevents new INSERT/UPDATE operations. The
second rechecks the frozen data, copies every neutral row into an independent,
read-only `retired_channel_module_bindings` archive, verifies the row count and
removes the live table. Historical rows survive later Channel deletion; rollback
restores all rows only when every Channel identity still exists, otherwise it
refuses and retains the archive. The host checks both journal entries, archive
freeze, absence of the live table and neutral records before accepting traffic.

For an existing database review affected rows first (PostgreSQL):

```sql
SELECT c.tenant_id, c.id AS channel_id, c.slug, b.module_slug, b.is_enabled
FROM channel_module_bindings b JOIN channels c ON c.id = b.channel_id
WHERE b.is_enabled IS NOT TRUE OR b.settings IS DISTINCT FROM '{}'::jsonb;
```

Migrate intended restrictions to tenant module policy or the content/product
owner's channel distribution policy before explicitly resolving these records.
The migration intentionally fails closed until that review is done. No module
must be granted or disabled tenant-wide automatically by this migration.

Artifact serving no longer requires explicit positive Channel module bindings:
its effective module policy resolves from Module Manager, tenant intent, and
operational maintenance. Request Channel identity and generation remain fenced
for artifact execution; unresolved legacy state blocks the transition rather
than silently exposing content.
