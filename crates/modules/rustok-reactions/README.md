# rustok-reactions

## Purpose

`rustok-reactions` is the optional shared owner for reusable reactions across
revisioned subjects owned by other RusToK modules.

## Current source slice

The module now provides:

- source-owned subject authorization through `rustok-reactions-api`;
- PostgreSQL/SQLite-compatible SeaORM migrations for tenant-composite owner state;
- immutable catalog snapshots bound to an explicit catalog revision;
- one bounded actor state per tenant, subject, and actor;
- aggregate counts updated in the same owner transaction as actor state;
- durable idempotency through the shared SQL owner-operation receipt
  ledger;
- deletion of reaction state when the subject owner emits `TargetDeleted`;
- bounded owner-only inspection and aggregate reconciliation;
- transport-neutral `ReactionReadPort` and `ReactionWritePort` implementations.

A reaction command UUID must equal the port idempotency key. The owner
authorizes the subject through its provider, serializes the subject row, and
applies actor state, aggregate changes and receipt completion in one transaction.
Apply and repair produce no outgoing events. A terminal command failure is
recorded after rollback when needed.

Reconciliation requires exact tenant scope plus `reactions:reconcile`. Inspection
is read-only. Repair is idempotent, bounded to one stored subject and rebuilds
only aggregate rows from valid actor states under the immutable current catalog.
Catalog or actor-state corruption blocks repair rather than silently changing
user selections.

## Ownership

Reactions owns catalog snapshots, actor reaction state, aggregate projections,
and aggregate repair. Producer modules own subject
existence, current revision, visibility, lifecycle and reaction policy. Profiles
owns actor presentation. Reputation, achievements and Notifications are
separate capabilities.

The Reactions owner never reads producer-private tables (Forum, Blog,
Comments, Profiles, Media, Groups or Commerce private tables).

## Deliberate limits

This slice does not add a background reconciliation worker, scheduler, second
producer adapter, GraphQL, REST, native server functions, UI packages, default
enablement, Forum vote migration, reputation or achievements.

The initial catalog revision is the producer-authorized subject revision. A
future independent catalog-revision contract requires an explicit API change and
migration rather than implicit reinterpretation.

## Degraded mode

The module remains optional and outside `default_enabled`. When it is absent,
producer owner commands remain available and reaction UI stays hidden.
Existing Forum votes remain unchanged.

This is the current composition fallback, not a tenant policy model. The accepted
target lets each producer own a typed surface policy independently: Blog may hide or
require reactions on posts without enabling/disabling Reactions itself, and Forum may
choose differently. Reactions owns catalogs, actor state, aggregates, and retention.
An unavailable provider must be represented explicitly or hide the entire surface by
declared policy; consumers must not fabricate a zero count. See
[`docs/architecture/settings.md`](../../../docs/architecture/settings.md).

## Entry points

- `ReactionsModule`
- `ReactionsService`
- `rustok_reactions_api::{ReactionReadPort, ReactionWritePort}`
- `ReactionReconciliationRequest`
- `RepairReactionSubjectCommand`
- `migrations::migrations()`

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Module Architecture Contract](docs/README.md)
- [Implementation Plan](docs/implementation-plan.md)

