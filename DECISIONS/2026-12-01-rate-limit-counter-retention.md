# Rate-limit counter retention

- Date: 2026-12-01
- Decision status: Accepted
- Implementation status: In progress
- Owners: `apps/server`, `rustok-cache`
- Extends: [Request trust](./2026-04-03-request-trust-and-tenant-hardening.md)
- Supersedes: None
- Superseded by: None

## Context

A bounded eviction cache can discard an active fixed-window counter before its
deadline. The next request for that identity starts a fresh window despite
the original quota. Idle expiration is also not fixed-window expiration.

## Decision

Memory rate-limit counters are process-local admission authority, not
best-effort cached data. Use a bounded map of fixed-size identity digests and
one ordered expiration record per key, with a shared mutex per limiter.
Reclaim expired windows before charging. If all 100,000 slots are occupied,
deny unseen identities with the existing backend-unavailable contract;
existing identities retain their original windows and quotas. Stats count
live windows, and cleanup retains its runtime-owned task.

## Sources of truth and ownership

The host rate limiter owns quota policy, window configuration and local
non-evicting counters. The Cache module owns the Redis fixed-window
counter primitive, connection lifecycle, key encoding, script and health
probe. HTTP and GraphQL adapters retain their existing key, namespace and
error mapping contracts. Redis failure must not fall back to local quota.
The Request trust ADR additionally requires HTTP to charge IP before any
optional bearer scope. Each counter charge retains its own window; this is
not a multi-key transaction, and a failed secondary charge does not refund
an admitted IP attempt.
Redis remains the distributed counter authority when selected.

## Invariants

No live counter is evicted for capacity. Each live key has exactly one
deadline; expired entries are removed before any new admission. Clones share
state. Timestamp sampling and mutation are serialized; no await occurs
inside the critical section. Retained identity size is fixed.

## Non-goals

Restart durability for the memory backend, Redis failover guarantees, and atomic charging across
multiple identity keys belong to separate contracts.

## Data, transaction, and concurrency boundary

No persisted schema changes. The memory backend uses one async mutex per
limiter; each expiry record is inserted and removed once. A large expiry
batch may require bounded work proportional to the namespace capacity.
Redis retains atomic script execution. Creation of a new counter and its
expiry now use one SET NX PX command, so partial script failure cannot leave
a newly created persistent counter. Existing expiries are not extended.

## Context dimensions

Existing trusted IP, tenant, OAuth app and namespace identity contracts
remain unchanged. The hash is derived from the exact canonical key bytes.

## Events and projections

No new events or projections. Existing backend-unavailable metrics count
capacity denials; live-key stats exclude expired windows.

## Failure semantics

At capacity, unseen identities fail closed rather than resetting an
existing budget. This can temporarily reject legitimate new identities.
Memory is not restart-durable or distributed. Redis deployments must
prevent eviction of live counters; use adequate memory and preferably
dedicated noeviction Redis. Readiness exercises two charges on a short-lived probe key and validates
the resulting counter and TTL; PING alone is no longer sufficient. This
does not prove retention or failover durability, and the server does not
enforce Redis configuration through CONFIG. Explicit TTL above the local
window fails closed without changing the existing counter. Shorter windows
and missing keys cannot always be attributed to mismatched settings or
lost state.

## Migration and cutover

Replace the in-process backend without a persistent migration. Existing
process restart semantics are unchanged. Keep Redis key format and windows.
Restricted Redis ACLs must also permit SET for atomic counter creation;
the probe uses the same script and a five-second TTL, without DEL or CONFIG.
Use identical rate-limit settings across replicas sharing a namespace.

## Alternatives considered

Eviction caches and LRU admission were rejected because they can discard
live authority. Unbounded maps were rejected for resource exhaustion.
Sharded quotas would change capacity semantics and are not introduced here.

## Verification

Add deterministic fixed-deadline/capacity regression, saturation regression
through the public limiter, and concurrent same-identity quota regression.
Redis regressions cover overlong TTL, health probe evidence and isolated
real-Redis admission. Compilation, tests and gatekeeper evidence remain pending.

## Consequences

Bounded state and exact local retention at the expense of fail-closed new
identity admission during saturation. Distributed retention remains an
operator and Redis deployment responsibility.
