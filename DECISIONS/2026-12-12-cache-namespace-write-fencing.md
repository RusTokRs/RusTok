# Cache namespace write fencing

- Date: 2026-12-12
- Decision status: Accepted
- Implementation status: In progress
- Owners: `rustok-cache`, `rustok-core`
- Extends: [RBAC cache-resolution consistency](./2026-11-02-rbac-cache-resolution-consistency.md), [Single-generation runtime bootstrap](./2026-12-01-runtime-bootstrap-single-generation.md)
- Supersedes: None
- Superseded by: None

## Context

Namespace rotation makes old physical keys unreachable. Retrying a write or CAS
with unchanged payload bytes against the new namespace defeats that boundary.
A coalesced source load or background refresh can also span a rotation before
the write method is invoked.

## Decision

Bind value-cache writes to the exact physical namespace captured at admission.
A rotation invalidates that admission; it does not authorize reusing the bytes
against a different namespace.

## Sources of truth and ownership

Cache owns namespace identity and physical-key admission; `rustok-cache-ports`
exposes the neutral `CacheBackend` write-epoch contract. Core consumes it
without re-exporting it. The token includes the trust bit so boot-to-trusted-zero
is a rotation. Use it on the same retained backend handle, not as a durable
revision or authorization credential. Outer instrumentation, recovery and
CAS-observation wrappers forward it; unversioned backends retain their existing
operations.

## Invariants

A generation change rejects the write rather than replaying old bytes.
Fenced CAS against an already superseded epoch returns mismatch without
touching the new namespace.
Reads and explicit key invalidation retain their bounded current-namespace
retry behavior.

## Non-goals

This fence covers locally observed rotations, not unobserved remote
invalidations. Administrative hot switching and fleet activation are separate.

## Data, transaction, and concurrency boundary

Capture the epoch before invoking a coalesced source loader. A stale refresh
retains both observed bytes and their epoch, so identical bytes in a newer
generation cannot authorize a replacement. Direct read/load/write sequences
outside these APIs must capture their epoch before source access or use existing
owner-specific fences. No database or credential changes.

## Context dimensions

The epoch is scoped to the retained backend and its observed namespace. It
does not encode request identity or replace owner-specific admission.

## Events and projections

Domain owners retain durable data generations and admission. This write
fence adds no event or projection contract.

## Failure semantics

Rotation during I/O returns an error: effects in the retired namespace may
have occurred, but the operation is not replayed. Callers must reload the
source rather than retry stale payloads.

## Migration and cutover

No persistent migration. The trait methods preserve the unversioned backend
contract.

## Alternatives considered

Replaying the same bytes is rejected because rotation is an invalidation
boundary. A check only before writing is insufficient if the subsequent
operation selects a different namespace.

## Verification

Regression sources cover in-flight writes, a source load spanning rotation,
equal-byte CAS across generations, and wrapper forwarding. This ADR does not
record compilation, scoped test execution or live Redis evidence.

## Consequences

Pinning physical keys and checking after I/O allows safe failure without a
long-held generation lock. Retired physical data remains subject to the
existing TTL policy.
