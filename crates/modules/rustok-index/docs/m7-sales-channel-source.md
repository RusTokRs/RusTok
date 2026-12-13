# M7 SalesChannel schema, bounded replay source, and retained deletes

Status: `source_complete_owner_execution_pending`

This slice publishes the Channel-owned replay contract for
`rustok-channel::sales_channel@1` without adding Channel semantics to Index core or the
server. The stable source now covers both current rows and retained hard-delete
identities.

## Ownership

`rustok-channel` owns the `channels` table, the `ChannelRuntimeSelected` composition marker,
the positive monotonic `channels.index_revision` storage contract, and the
`channel_index_tombstones` replay-identity table. The owner crate does not depend on
`rustok-index` and does not construct generic Index mutations.

`rustok-distribution` owns the selected cross-module adapter because it already composes both
Channel and Index. The source implementation uses `rustok-index-ports` for its schema,
bounded scan/load interface, and deterministic replay UUIDs. Runtime registration and
event persistence remain in the host adapter. The adapter registers one schema and one
host-database-aware source factory
only when `ChannelModule` participated in runtime extension registration.

`rustok-index` owns generic schema/source registration, deterministic event identity, immutable
source registry materialization, replay jobs/checkpoints, reconciliation, mutation persistence,
and query execution. The server remains Channel-agnostic.

## Schema

`rustok-channel::sales_channel@1` is `LocaleMode::None` and declares six required scalar
fields:

- `id: uuid`
- `slug: string`
- `name: string`
- `is_active: boolean`
- `is_default: boolean`
- `status: string`

The required `id` field duplicates `EntityKey.entity_id` intentionally so
future link schemas can target stable Channel UUID identity without changing the
already published v1 fingerprint.
The schema itself is link-free. `settings` is intentionally omitted because the generic Index
value contract does not currently expose a JSON field type. Channel targets, module bindings,
OAuth applications, and resolution policies remain owner-domain data and are not flattened into
this schema.

## Replay source

The selected `sales-channel-postgres-primary` source:

- reads only Channel-owned `channels` and `channel_index_tombstones` tables;
- requires exact tenant and exact schema scope;
- scans live and deleted identities in stable `channel_id` UUID order with one-row lookahead;
- persists an opaque cursor containing only `channel_id`;
- never orders or paginates by mutable `index_revision`;
- supports bounded targeted loads over exact non-localized entity keys;
- rejects locale-bearing targeted keys;
- rejects nil tenant/channel identities and non-positive revisions;
- rejects any live/tombstone coexistence for the same `(tenant_id, channel_id)` identity;
- emits generic `IndexMutation::Upsert` records for live rows and `IndexMutation::Delete`
  values for retained deletes;
- derives stable event UUIDs from tenant, channel, and source revision for both mutation kinds;
- maps storage failures to one bounded retryable code and contract/backend failures to bounded
  permanent codes.

`index_revision` is the mutation `source_version`; it is not the scan cursor. A PostgreSQL
trigger advances it exactly once for every Channel update and rejects revision exhaustion.
The SeaORM owner model and public Channel DTOs do not expose the storage-internal column.

## Retained deletion and identity reuse

A `BEFORE DELETE` trigger stores the exact Channel identity at `OLD.index_revision + 1`.
The tombstone table has no foreign key back to `channels` or `tenants`, so owner deletion and
tenant cascade cannot erase the replay identity before Index observes it.

A recreated `(tenant_id, channel_id)` is seeded strictly above the retained delete version.
The retained row is removed only after the live revision is greater. Equal or lower live
revisions fail the owner write instead of allowing a stale upsert to suppress a delete.
Channel identity moves retain the old key at the newly advanced revision and clear the new key
only after the same strict supersession check.

The replay query unions current rows and retained deletes, then computes an exact identity
count. A count other than one is a permanent source-contract failure; the adapter never chooses
nondeterministically between live and deleted state.

## Composition

The core distribution registers the Channel bridge before immutable schema registry
materialization. Product bridges remain separately feature-gated. A partial/test registry that
omits `ChannelModule` receives neither a false SalesChannel schema nor a false source factory.

The host later constructs all selected PostgreSQL source factories atomically before freezing
`SharedIndexSourceRegistry` and publishing the replay runtime. No scheduler or background task is
started by this slice.

## Incremental delivery through Events

`ChannelService` is the producer. The committed fact is an exact SalesChannel identity and
its minimum owner revision, with tenant scope in the envelope. Channel create, update,
activation, deletion and default changes write that fact in the owner transaction via the
host-selected `TransactionalEventBus`. A promotion or demotion also invalidates the other
changed identity, and identical commands do not publish. The event carries no settings,
snapshot payload, or transport choice. A transactional publication failure aborts the
command. Bulk SQL changes and tenant cascades remain covered by replay/reconciliation,
not by command publication.

The named consumer is the Distribution SalesChannel Index listener, registered through
the existing PostgreSQL Index source factory. It uses the exact current live row or retained
tombstone. A missing or behind source does not acknowledge; successful delivery is returned
only after the generic Index mutation path commits. Redelivery and out-of-order events use
the canonical source mutation ID, so an older notice can converge to a newer revision without
creating a duplicate mutation. This reuses Events retry/retention and the Index inbox.
Tombstone removal must remain gated on relevant consumers and replay checkpoints.

The host setting `events.sales_channel_index_refresh_enabled` defaults to false. The same
admitted writer is supplied to REST and native Leptos commands; Events still controls
Outbox or Iggy. Enable only after the selected PostgreSQL profile, schema/replay coverage and
both transport paths are admitted. Withdrawing the setting stops new publication, not
delivery of already committed events. Reconcile the owner on re-enable to cover changes
made while off. No route, broker group, or storefront serving switch is added here.

The retained `sales_channel_index_events_postgres` packet uses a disposable PostgreSQL
database provided explicitly by `RUSTOK_SALES_CHANNEL_EVENTS_TEST_DATABASE_URL`. It passed
on isolated PostgreSQL 16.13 on 2026-12-07, exercising the Outbox relay, the canonical
acknowledged module dispatcher, duplicate and behind-source delivery, and owner rollback
when the transactional publisher refuses the write. A separate
`configured_iggy_delivers_sales_channel_to_index_without_outbox` packet starts the selected
Iggy runtime and requires Index state before observing the broker acknowledgement. It
passed on isolated PostgreSQL 16.13 and Iggy 0.10.0 on 2026-12-07, without an Outbox
table. The scoped server and Leptos SSR build checks also passed. These runs verify the
local paths, not deployment admission.

The Outbox packet also starts with the runtime registered but the tenant schema
missing in PostgreSQL. The listener's first writes fail without any Index rows
or inbox receipts. Both original events stay pending with a retry scheduled;
after schema registration a new relay instance delivers the same events once
and acknowledges them only after Index has persisted both revisions.
It also queues a rename and deletion for one Channel before the next relay run.
Both original event IDs are acknowledged, but the Index inbox grows by only one
mutation: the latest tombstone. The earlier rename cannot restore a live row.

### Fresh isolated replay check

The [2026-12-11 PostgreSQL 16.16 / Iggy 0.10.0 run](https://github.com/RusTokRs/RusTok/actions/runs/48821309200)
passed `product_refresh_redelivery_uses_real_postgres_and_iggy_adapters` without
a skip. The SalesChannel test did not start: its test binary failed to compile
because the broker-only relay fixture omitted `EventRuntime::iggy_consumer_runtime`.
The fixture now explicitly has no Iggy consumer runtime, as required by that
negative test. The isolated workflow builds both test binaries before starting
services. The [follow-up run](https://github.com/RusTokRs/RusTok/actions/runs/48857361984/attempts/2)
again passed Product/ProductVariant on the real broker, but SalesChannel stopped
before delivery because its truncated fixture lacked the journal generation
column. The server fixture and the production installer now use the same
ordered Events journal migrations. The [next run](https://github.com/RusTokRs/RusTok/actions/runs/48955069028)
reached the SalesChannel completion assertion, but the old fixture assumed
revision 1. The first Channel is promoted to the default before its create
event, advancing the owner revision. The fixture now compares the actual
committed owner revision and live Index row before accepting the broker
offset. The [2026-12-12 isolated rerun](https://github.com/RusTokRs/RusTok/actions/runs/48957058792)
on commit `d1965df` passed both the Product/ProductVariant redelivery and the
SalesChannel configured-Iggy test, without skips, on PostgreSQL 16.16 and
Iggy 0.10.0. SalesChannel reached the exact committed owner revision before
the broker offset was accepted. This closes the isolated M7 Events gate,
not deployment admission or a storefront cutover.

## Explicitly open

- deployment-specific SalesChannel delivery admission and production enablement;
- tombstone retention and purge admission after every relevant consumer checkpoint is newer;
- persisted per-tenant schema application;
- owner snapshot/high-watermark semantics beyond bounded multi-pass reconciliation;
- any future variant-level channel eligibility, only if an owner exposes that
  specific operation; [M7 channel visibility is Product-owned](m7-product-sales-channel-convergence.md)
  and does not synthesize a ProductVariant-to-SalesChannel link;
- Channel target, binding, and resolution-policy schemas;
- authoritative Storefront/Admin/Search consumer cutover;
- retry/backoff/dead-letter scheduling and graceful host task ownership;
- retained PostgreSQL delete/recreate, replay, restart, drift, freshness, and equivalence
  evidence.

Runtime capability presence does not establish persisted schema readiness. Consumers must not
query this schema authoritatively until the exact tenant schema is applied and the relevant
replay/evidence admission is complete.

## Validation ownership

The linked Outbox run is isolated integration evidence. Deployment profile
verification and release admission remain maintainer-run.

The [2026-12-11 isolated CI run](https://github.com/RusTokRs/RusTok/actions/runs/48839756196)
compiled both test targets and passed real Product/ProductVariant redelivery.
The SalesChannel test stopped before its delivery assertions: it still looked
for the previously shared raw transport rather than the configured journal
publisher's broker. The fixture now reads offsets from that publisher's actual
broker without exposing a new transport handle. The later passing CI run is
recorded above.

The fixture correction [compiled in CI](https://github.com/RusTokRs/RusTok/actions/runs/48857361984).
The run stopped before either live test because Docker Hub authentication timed
out while fetching the pinned Iggy image. The same failed job was rerun without
changing the broker version or admitting SalesChannel on unverified evidence.
