# Artifact Security State Boundary

Status: Accepted

Date: 2026-07-22

## Context

Registry yanking, tenant enablement, quarantine, and emergency revocation have
different meanings. Treating a yank as an execution disable would silently
rewrite tenant intent; treating an emergency compromise as ordinary discovery
metadata would leave an admitted artifact executable.

## Decision

`rustok-modules` owns a global security aggregate keyed by the immutable
artifact release tuple `(slug, version, payload_digest)`. Its state is one of
`clear`, `quarantined`, or terminal `revoked`.

`ModuleControlPlane::artifact_security` exposes three separately authorized
commands:

- `quarantine`: clear -> quarantined;
- `clear_quarantine`: quarantined -> clear;
- `revoke`: clear or quarantined -> revoked.

Every command requires an actor, policy revision, reason code/detail,
idempotency key, and expected security revision. State and a redacted outbox
event commit atomically. Exact completed receipts are stored for replay.
Quarantine can be cleared only by its explicit command; revoked releases never
return to clear. These transitions never update tenant module enablement rows.

Registry status is read separately. `active` and unlisted external releases
remain eligible for this security check, `yanked` is retained as a discovery /
install fact rather than an emergency stop. Registry mutations invalidate prior
execution leases without denying fresh admission solely because of a yank;
unknown registry status fails closed. Quarantine and revocation block new execution
through `ModuleEffectivePolicy`; the policy revision includes the security
snapshot but no grant contents or resolver error text.

## Execution effect serialization (2026-11-27)

Quarantine, clear and revoke acquire the permanent platform slug activation
lock before reading or writing the security aggregate, in a read-committed
owner transaction. SQL effect admission holds the same lock and checks the
lease's exact clear security revision after the lock wait. This protects the
implicit clear revision zero even before a security-state row exists. Clearing
quarantine advances the revision, never restoring prior execution authority.
The emergency writer does not consult the lifecycle journal mutation guard.
The server host authorizer runs on that same owner transaction before the
platform slug lock. It acquires the tenant, direct-user, session, policy, and
current RBAC role fences first and retains them through the security-state,
receipt, and outbox commit. Exact idempotency replay also requires current
authorization; a cached request snapshot alone is not sufficient. Because a direct
credential can expire while waiting for the platform slug lock, the owner
rechecks the earliest credential deadline immediately before both new-state
and exact-replay commits, after all durable writes; expiry rolls the entire
transaction back. For a new quarantine/revoke the platform slug fence precedes exclusive security
epoch admission. PostgreSQL reserves the epoch relation in ROW EXCLUSIVE NOWAIT
before FOR UPDATE; governed commit readers reserve ROW SHARE NOWAIT before
FOR SHARE. This prevents an implicit relation lock upgrade after locking the
singleton. Conflicting relation admission aborts the owner transaction; ordinary
row-level epoch serialization is unchanged. The lock covers short SQL transactions, not guest execution
or external calls; a security action waits for an already-admitted SQL
transaction to finish.
Registry status has a separate monotonic release authority witness (migration
000096), and registry publication/yank/unyank share the same platform slug fence.
Serving SQL effects check both security and registry authority for every artifact
in the selected closure. See the execution capability lease ADR for rollout and
lock ordering. Old writers and leases must be drained before rollout.

## Consequences

- Emergency disable has a durable, revisioned, owner-owned path independent of
  marketplace discovery and tenant intent.
- Install/runtime policy can explain whether a release was yanked, quarantined,
  or revoked without conflating those states.
- A security-state row is global to the release digest, so every tenant and
  platform installation observes the same emergency decision.
- Maintenance/channel and node readiness remain separate Phase 8 inputs and
  must be added to the same effective-policy evidence before universal routing
  adoption.

### Exact durable security epoch advancement

Security epoch advancement now requires a transaction-capable connection: the owner reserves the exclusive singleton fence, observes the predecessor, and validates both UPDATE RETURNING and the persisted exact successor, reason and storage-normalized timestamp before committing its transaction/savepoint. A suppressed or rewritten effect rolls back the attempted advancement; enclosing quarantine/revocation transactions must still roll back on error. SQLite's shared and exclusive fence reserve the writer with a zero-row UPDATE, avoiding row-trigger effects during validation. PostgreSQL retains READ COMMITTED, complete visibility, NOWAIT relation admission and intentionally blocking canonical singleton row serialization. Source regressions cover SQLite and opt-in PostgreSQL; execution remains pending. This does not prove the registry/activation/RBAC/Outbox cross-owner lock hierarchy.
