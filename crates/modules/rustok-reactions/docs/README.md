# Reactions module contract

## Purpose

`rustok-reactions` is the first-party owner for configurable, tenant-scoped reactions across entity subjects.

## Scope

- Reaction subjects, catalogs, actor states, and aggregate counts;
- Idempotent command receipts and atomic transition facts;
- Reconciliation inspection and repair.

## Integration

- Uses shared durable owner-operation receipts and handles `TargetDeleted`;
- Exposes `rustok-reactions-ports` independently of storage; producers use `rustok-reactions-embedded` only for native host registration.

## Related documents

- [Crate README](../README.md)
- [Implementation Plan](./implementation-plan.md)

`rustok-reactions` is an optional first-party owner. The shared SQL receipt ledger
provides operation idempotency. Events delivers subject deletions.

Reads and writes use the owner ports. Reconciliation runs in the owner
service. The crate currently imports the shared receipt implementation from
`rustok-outbox-storage`. Its receipt and clock tables are separate from
`sys_events`. Subject cleanup uses the host's acknowledged `TargetDeleted`
delivery in either profile.

## Runtime composition

Module registration initializes immediate and deferred
`ReactionSubjectProvider` registries. A producer provider authorizes the exact
tenant/source/kind/subject/revision and returns the bounded reaction catalog.
Missing providers and unavailable subjects fail closed.

## Producer settings boundary

Composition availability is not producer intent. Blog and Forum each own their typed
reaction-surface policy; Reactions owns reaction state and never toggles a producer
module. Enabling Reactions for one producer does not opt another producer into the
feature. Disabling a producer surface retains Reactions-owned data, and provider
unavailability must not be projected as a false empty/zero state. The canonical policy
matrix is in
[`docs/architecture/settings.md`](../../../../docs/architecture/settings.md).

## Persistence boundary

The owner schema contains:

- `reaction_subjects`: one tenant-composite serialization row per producer
  subject;
- `reaction_catalogs`: immutable JSON catalog snapshots by subject and revision;
- `reaction_actor_states`: one bounded selected-key set per subject and actor;
- `reaction_aggregates`: one non-negative count per subject and reaction key.

All child tables carry `tenant_id` and use tenant-composite foreign keys. The
schema deliberately does not store producer routes, titles, visibility, content
or profile presentation.

## Command boundary

`ReactionWritePort::apply_reaction` requires deadline and idempotency semantics.
The command UUID must equal `PortContext.idempotency_key`. User callers may only
act as their own UUID; service/system callers require `reactions:act_as_actor`.

The service authorizes the producer subject before persistence, admits the
shared operation receipt, synchronizes the immutable catalog snapshot, and
serializes the subject row. It updates actor state, aggregate deltas and the
receipt in one transaction. A rolled-back command records its typed failure
after the transaction is released.

Single-selection replaces the previous key atomically. Multiple-selection is
bounded by the authorized catalog. Removing an absent key, adding an already
selected key and replaying a completed receipt leave actor state unchanged.

## Reconciliation boundary

`inspect_reconciliation` and `repair_reconciliation` require exact tenant scope
and `reactions:reconcile`. Repair additionally requires a non-nil command UUID
equal to the write idempotency key and uses the shared receipt ledger.

Inspection is read-only and bounded to one subject, at most 1,000 actor states,
128 aggregate rows and 64 reported issues. Repair serializes the subject and
reconstructs only `reaction_aggregates` from valid actor selections under the
immutable current catalog. A drift repair replaces aggregate rows
and completes its receipt atomically. A clean repair is a receipt-only no-op.

Missing/corrupt current catalog, non-positive actor-state revision, corrupt or
duplicate selections, selection-limit violations and keys outside the catalog
block mutation. Repair never changes actor selections, catalog snapshots or
producer-private state.

## Catalog compatibility

The initial catalog revision equals the producer-authorized subject revision.
A revision cannot be rebound to different catalog JSON. Catalog advancement
cannot remove a key with live aggregate state; reconciliation must happen first.

## Exclusions

No background repair worker/scheduler, second producer adapter, transport, UI,
default enablement, reputation, achievement or Forum vote migration is included.

## Verification

The owner-operation regression exercises apply, exact command replay, drift
repair and repair replay in a database provisioned with the shared receipt
schema and clock. It invokes the module's registered `TargetDeleted` handler
through acknowledged Events dispatch and covers unrelated targets, cross-tenant
delivery and duplicate deletion. The fixture runs without `sys_events`.

```bash
cargo test -p rustok-events reactions
cargo test -p rustok-reactions
cargo check -p rustok-reactions --all-targets
node scripts/verify/verify-reactions-foundation.mjs
node scripts/verify/verify-reactions-owner-persistence.mjs
node scripts/verify/verify-reactions-events-reconciliation.mjs
git diff --check
```

Tests, checks, digest/lockfile generation and runtime evidence are maintainer-run.
