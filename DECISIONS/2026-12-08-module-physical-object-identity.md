# Modules physical object identity

- Date: 2026-12-08
- Decision status: Accepted
- Implementation status: In progress
- Owners: rustok-modules
- Extends: [Direct object-store runtime and owner-local lifecycle](./2026-07-22-direct-object-store-runtime-owner-local-lifecycle.md)
- Supersedes: None
- Superseded by: None

## Context

A database GC claim revision does not fence an already dispatched object-store
delete. A reused physical key can make an old worker delete newly published
bytes. A digest identifies content, not an incarnation of stored content.
A create-only put alone cannot prevent reuse after deletion.

## Decision and ownership

Modules owns permanent physical allocation evidence in its own database.
The storage runtime remains a direct object-store composition library.
Use opaque, never-reused physical identities for private data and for each
future physical generation of a published digest. Logical digest references
continue to deduplicate content; resolve them to one active physical generation
through the Modules owner, not through a storage listing or cache.

The first implementation slice covers direct private object and chunk uploads.
The permanent allocation table is keyed globally by storage key and records
tenant, data owner, namespace instance and publication state. It is not a
second object metadata index. The current live object/chunk row remains the
owner reference; allocation evidence remains even after that row disappears.

## Invariants and transaction boundary

Reserve the exact key and commit before any external create. A duplicate
allocation is an error, never a retry using that key. The only state transition
is reserved to published, in the same owner transaction as live metadata.
The database forbids deletion and identity/state reset. No remote storage
call holds the owner SQL transaction. Failed or ambiguous operations preserve
the allocation indefinitely. Reserved keys may have an in-flight write and
do not authorize collection; future orphan reconciliation must establish
terminal publication authority before deleting them.

Collection requires the exact owner scope, live-reference and retention
checks and a durable claim before deletion. Only permanent published identities
authorize expired-claim takeover; an already absent object may complete that
claim. An old collector cannot delete a later upload through the canonical
allocator. Unregistered keys cannot be reclaimed automatically. The direct
upload slice does not establish independent retention-hold atomicity or
authorize cleanup of other object classes.

For the future digest CAS cutover, a durable active mapping and a separate
physical generation ledger must be bound to publication reservations and GC
claims. Retire a generation before deletion and never publish into a retired
key. Completion must validate the exact generation and claim; absent bytes
are not evidence for a different generation. A fresh generation may use
the same logical digest, not the same physical key.

## Context and projections

Private allocations use tenant/owner/namespace context and PostgreSQL tenant
RLS; platform CAS generations use platform authority. Authorization and policy
remain owned by the command and effect fences. No additional event, UI,
channel, locale or currency authority is introduced. Inventory is evidence,
not an allocation authority.

## Migration and failure semantics

Drain old writers and collectors before applying the migration. New direct
private object/chunk allocations retain the calendar/shard policy and use
the disjoint object and part suffixes. Confirm those suffix spaces are unused
before cutover. Existing bin/chunk/snapshot and digest keys retain their
references without guessing deleted history. Older queued collection can
perform its initial delete; interrupted older claims require offline
reconciliation. Never prune the allocation table or downgrade it.

The remaining CAS and copy/snapshot/restore writers require a coordinated
cutover with actual byte verification, a drain of old effects, and retention
of historical allocation evidence. The target digest layout and migration
must be specified before changing those writers. There is no automatic
legacy recovery based on a missing candidate or expired lease.

## Alternatives and consequences

Provider-specific conditional delete is not a portable Local/S3 authority.
Time-limited worker leases and digest-only keys leave external ABA possible.
Permanent allocation trades one bounded database row per attempt and a
separate reservation transaction for non-reuse; reserved orphan bytes need
a later safe reconciliation protocol. The shared storage library owns no
domain ledger.

## Verification

Verify migration and immutability on SQLite and PostgreSQL including RLS,
concurrent allocation, ambiguous writes, metadata rollback, deterministic
collision after GC, delayed old deletion, absent-object retry, live chunk
protection and interrupted-claim recovery. Verify all storage providers and
the later coordinated CAS/copy cutover before declaring the decision
implemented. Tests and migration execution are not yet certified.
