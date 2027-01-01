# `rustok-api` Documentation

`rustok-api` is the shared web/API adapter layer of the platform. It holds common
request/auth/tenant/channel/GraphQL contracts needed by the host layer and
module transport adapters, but which should not live in `rustok-core`.

## Purpose

- publish the canonical shared host/API contract;
- keep reusable request, auth, tenant, channel and GraphQL-facing primitives outside `apps/server`;
- give module crates a common transport-adapter foundation without duplicating web-layer contracts;
- publish neutral port primitives (`PortContext`, `PortError`, `PortCallPolicy`) for transport-agnostic ports.

## Storage scope

[StorageScope](../src/storage_scope.rs) carries the host's immutable storage
binding through native adapters and batch keys. GraphQL validates the active
binding, authenticated actor and any legacy client hint. Axum's
`RequestStorage` extracts the same binding, route slug and default language.
An adapter accepting an existing UUID or port context must verify its caller
first. A non-nil UUID alone conveys no authority. Keep `for_adapter` at
existing wire or infrastructure boundaries.

For trusted native repositories the server feature supplies `rows`,
`children`, `insert_on` and `delete_links_on`. The physical partition column
belongs to the migration. A child query joins the bound parent, even after
an earlier parent lookup. Bulk inserts partition every row, check the affected
count and split large batches within the caller's transaction. The caller
must roll back on any failure. Native query builders are for trusted adapters
only. Application commands should receive a bound store with domain operations.

`insert_generated_on` appends one bound row through the caller's transaction.
The generated primary key must be unset. Other unset fields use database
defaults. The adapter supplies the partition and checks that one row was
inserted. Forum uses this operation for its shared journal sequence and
database timestamps.

`insert_legacy_on` adapts models that still map the physical partition
column. The caller leaves that field unset. The adapter supplies the binding
and returns the row with defaults and generated keys. Forum split and fork
use it while the shared topic, reply and revision models are being migrated.

For multi-table writes, `predicate` and `same_partition` qualify the bound
rows and joins. `upsert_on` includes the physical binding in the conflict
target. `upsert_if_changed_on` uses that same target for one row and compares
a non-null business column inside the write. It returns true for an insert or
a changed value and false when the existing value matches. Forum uses this
result to publish only actual vote changes. `lookup_credential` returns the
matched row and scope together.
The caller still checks expiry and current access. Use `work_partitions` for
an ordered operator sweep and `next_work_partition` for a rotating worker.
`ModuleWorkItem::for_partition` and `partition_scope` bind discovery to the
worker's existing payload contract. Recheck authority before committing.

## Bound tables

The server feature exposes [BoundTable](../src/bound_table.rs) for a single
owner table with one UUID primary key. The migration defines the physical
schema. The SeaORM model contains the business columns only. The adapter
reserves the partition column and binds its value on insert, lookup, page,
limit check, conditional update and post-write read. It exposes neither the
connection nor an arbitrary SQL or query-builder callback.

Use `TableSource::from_host` in router composition. Axum extracts a fresh
table from the request. Authenticated GraphQL resolvers use
`BoundTable::from_graphql`. Missing, inactive and nil bindings fail closed.
An authenticated principal must match the active binding. Role checks and
current module admission remain mandatory. A bound table belongs to one
operation and must never be cached in router state.

For an insert limit, use the same business key for all competing writers.
The adapter includes the table and partition in the PostgreSQL transaction
lock. A separate count at READ COMMITTED observes the preceding commit.
SQLite reserves the writer before counting. `update_if` rejects key changes
and checks the expected value in the write. Both writes reread their result
inside the transaction before returning it. A port context for a subsequent
effect inherits this binding.

This embedded adapter assumes trusted native composition. It provides no
sandbox for arbitrary code with independent database access. For edits of a locked
existing root with a direct child and transactional event, see
[bound writes](../../rustok-core/docs/README.md#bound-writes).
Keep owner transactions for unsupported joins and composite primary keys.

## Bound operations

`require_bound_graphql_auth` checks permissions and matches the active project
to the authenticated principal. It is a preflight. Owners still enforce live
authorization. `SharedModuleEffectivePolicyReader::all_enabled_for` checks
the requested modules against one snapshot and rejects missing or duplicate
decisions. `PortContext::scoped_uuid` preserves the two-stage UUIDv5 identity
for deliveries. A key alone grants no access.

The embedded storage namespace reader accepts the caller's transaction.
SQLite accepts native and canonical text UUIDs and rejects ambiguous rows.
Order selects its default locale through the Tenant transaction contract.
Missing or invalid language authority can no longer yield a fabricated
Order display or authoring locale.

## Scope

- request context types, transport-agnostic port context/error/policy primitives and auth/tenant/channel host contracts;
- GraphQL helper types and error helpers shared across modules;
- host-composed fresh GraphQL read authority handle (fail closed on missing
  provider, tenant mismatch or unavailable original authority);
- server-only `request::NativeReadScope` and `NativeReadAuthority`: an
  explicit trusted native POST admission or a document GET continuation, not
  a credential DTO. Use `NativeReadScope::read` for the whole owner read
  future (including extraction and authorization). The document provider
  must reestablish the exact original request scope while polling the
  future, validate the actual request before and after the read, and refuse
  once the original lifetime ends. Missing/mismatched transport or refusal
  never returns protected data or invokes a fallback. Owner permission and
  module policy checks still apply; commands do not use this read facility;
- reusable read/write/event-replay/best-effort port enforcement without module-specific business logic; consumer migration is anchored in `rustok-region` and continued for tenant, channel, product, customer, media, workflow, RBAC, tax, fulfillment, payment, pricing, cart, inventory, comments, search, order, index, email delivery, outbox relay and page-builder publish paths;
- `WebhookRouteFactory` resolves an active signed-webhook destination. `JobContextFactory` restores the original context of persisted work, which can refer to an inactive project. The two operations have different admission rules. Neither authorizes execution by itself.
- Public delivery language is selected from the defining Channel port. Independent operations receive a canonical `RuntimeLocale`; they do not use a Tenant publication grant.
- `LocalePolicyPort` supplies the current language settings for application operations. `LocalePolicy` carries the revision, default language and entries. The host binds a reader that verifies the project before returning the snapshot. This read grants no management authority and does not replace request-level language negotiation.
- request-level locale/tenant/channel resolution and shared selection of localized owner values; request preferences and defaults exclude storage-only `und`, and ranked header selection skips inadmissible identities. Repeated HTTP Accept-Language fields share one byte/range budget and one quality order. Explicit query/header/cookie choices remain single preferences; otherwise the host tries ranked browser preferences against one tenant policy snapshot before using the site default. Browser negotiation retains canonical exclusions and ranked wildcards. The most specific named range controls exclusion, duplicate identities retain highest quality, and only unmatched enabled locales qualify for a positive wildcard. If every installed language is excluded, language negotiation remains advisory and the host serves the site default.
- display selection excludes malformed and storage-only `und` rows, even when requested or configured as fallback; storage inventory remains separate;
- host/storage locale projection over the canonical `rustok-ui-i18n` Unicode/CLDR normalizer, retaining the platform's 32-byte normalized locale width and `RuntimeLocale`/`TenantLocale` vs `StoredLocale` provenance boundary;
- `RequestContext` is a projection of trusted tenant/auth/channel/locale request extensions; it does not reconstruct tenant or locale authority when middleware evidence is absent.
- absence of module-specific resolvers, controllers and business logic.

## Integration

- used by `apps/server` as the shared composition/root API layer;
- module crates may depend on `rustok-api` when their GraphQL/REST adapters need shared host/API contracts;
- default surface does not depend on `rustok-core` and publishes neutral contracts directly;
- `runtime` enables the SeaORM-backed `HostRuntimeContext` without HTTP or GraphQL frameworks;
- `server` includes `runtime` and adds server-side request/GraphQL integration through Axum and Async-GraphQL;
- outbox runtime composition remains host-owned, so `rustok-api` does not depend on it;
- must not be duplicated in `apps/server` or in per-module helper crates.

## Verification

- structural verification: local docs and root `README.md` must remain synchronized;
- targeted compile/tests run when shared request/auth/channel/GraphQL/port contracts change;
- `cargo tree -p rustok-api --no-default-features` must not contain `rustok-core` or `rustok-outbox`;
- changes to the host/API layer must be accompanied by synchronization of consumer docs.
- UI route/query/input helpers belong in `rustok-ui-core` and `leptos-ui-routing`.
- UI message catalog changes should be made in `rustok-ui-i18n` or its framework adapter crates and verified there.

## Related documents

- [README crate](../README.md)
- [Implementation Plan](./implementation-plan.md)
- [Platform documentation map](../../../../docs/index.md)

## Admin sign-in

`context::LoginTenant` describes whether the admin form must ask for a slug.
`Select` carries no tenant list. `Fixed` carries the active installation slug.
This public form hint grants no session or tenant authority.
