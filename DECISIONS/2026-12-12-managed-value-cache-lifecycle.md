# Managed value-cache lifecycle

- Date: 2026-12-12
- Decision status: Accepted
- Implementation status: In progress
- Owners: `rustok-cache`, `apps/server`
- Extends: [Cache namespace write fencing](./2026-12-12-cache-namespace-write-fencing.md), [Single-generation runtime bootstrap](./2026-12-01-runtime-bootstrap-single-generation.md)
- Supersedes: None
- Superseded by: None

## Context

A registry of concrete backends cannot retire targets held by existing
consumers. Replacing the service or clearing its registry is not a valid
lifecycle transition. Shutdown must retain value caches while admitted
workers and event handlers are being drained.

## Decision

The Cache service registry publishes stable managed handles for all
deployment-selected value backends. Concrete targets remain behind the
handle. The host invokes terminal retirement after attempting the ordered
worker and event drains. Existing caches remain available during the drain.

## Sources of truth and ownership

The runtime owns the shared terminal admission fence. Cache owns the
registry and managed targets; the host owns shutdown ordering.

## Invariants

Retained consumer handles cannot resume serving after retirement, and late
construction cannot publish a target. A cache service first initialized
after the stop signal is born with value-backend admission closed. Repeated
retirement is safe.

## Non-goals

The drain does not supersede host worker failure accounting or provide a
compensation guarantee. This decision does not expose administrative hot
switching.

## Data, transaction, and concurrency boundary

The registry serializes terminal admission closure against construction
publication. It releases registered targets after closing admission.

The handle takes a short target snapshot without holding a mutex across
I/O, checking terminal admission before and after target selection.
Retirement itself does not wait. The runtime follows it with
`wait_for_retired_value_backends`, which takes exclusive access to the
shared admission barrier after terminal closure. Backend I/O and actual
construction hold cancellation-safe read leases.

Managed write tokens include an independent process-local target activation
identity, stripped only after verifying it against the admitted target.
Equal namespace generations across target recreation do not authorize stale
writes. This extends the namespace fence without changing Redis key formats
or durable generations.

## Context dimensions

Terminal admission is runtime-wide. Target activation identity is local to
the process and independent of the cache namespace generation.

## Events and projections

Explicit local caches, Redis coordination, namespace generation authority
and invalidation transport remain separate. Terminal value-cache retirement
does not stop them or change their backend.

## Failure semantics

Admitted I/O may still settle against the retired target; an operation
that observes retirement before acknowledging its result returns an error.
A source load spanning retirement cannot publish through a retained handle.
A bounded host timeout records an incomplete drain rather than claiming
success. Source loaders outside backend I/O are fenced, not awaited;
cancellation of a local I/O future does not prove a remote command was not
executed.

## Migration and cutover

No persistent migration or dependencies. Runtime mode and Redis target
remain fixed for the serving path; candidate preparation is not publication.

## Alternatives considered

Replacing the service or clearing a registry of concrete backends leaves
retained handles able to use retired targets. The shared terminal fence
closes those existing handles as well as new admission.

## Verification

Regression sources cover retained clones, late construction, late source
fills and initialization after shutdown. Architecture guards require
generation and reconciliation delegation. This ADR does not record
compilation or scoped test execution.

## Consequences

Candidate preparation is separate from activation: the serving runtime and
its clones own one resolved target, and preparation constructs an unpublished
target using the same constructor. Require an explicit deployment mode and
resolved URL rather than reading environment again. The host must authorize
the operation and resolve secrets; no tenant settings write invokes it.
Only one preparation may run per runtime at once; it holds a cancellation-safe
admission lease, uses a bounded deadline and cannot succeed after observing
terminal retirement. A probe uses the existing production Redis primary with
no fallback, or the existing memory capacity policies, and verifies health,
binary write/read, CAS and invalidation. Probe keys are unique and expire;
the probe does not register generations or update serving health metrics.
A prepared target is not proof of fleet readiness, all namespace ACLs, or
authority to activate. Activation must revalidate and establish a
generation-wide admission/drain barrier before publication.
It must use a distinct write-token activation identity for every replacement,
coordinate namespace recovery and subscribers, and reject activation after
shutdown. The reversible local barrier reserves the existing fair I/O write
lock with a single transition owner and a bounded acquisition deadline.
Admitted operations can settle; new I/O is rejected while the writer waits
or owns the barrier. New construction waits instead of returning a permanently
rejected handle on rollback. Dropping or cancelling the owner restores
admission unless terminal retirement intervened. No target or activation token
changes on rollback. The acquisition deadline does not bound the owner's guard
lifetime. This is only a local future drain, not a distributed effect fence.
Construction and invalidation wait at the reversible barrier; rejecting
an invalidation could retain stale values on rollback. Terminal retirement
wakes waiters without waiting for the transition owner.
For an explicitly memory-only runtime, a prepared candidate is bound to its
runtime and activation revision. All new value targets are built by the
existing factory and checked before an exclusive, registry-serialized
publication. Each retained handle receives a fresh activation identity.
Cancellation before publication leaves the old targets intact; terminal
retirement wins if it acquires the registry lock first. Local invalidation
transport, namespace authority and deployment mode are unchanged.
Redis candidate preparation now samples registered physical value prefixes,
deduplicates capacity-policy variants, and probes reserved random TTL keys
under the observed physical namespace. For a unique generation state it
reads the canonical candidate Redis counter without invoking recovering
stores, rejects malformed/exhausted values or regression below a trusted
local floor, and probes the observed candidate generation's physical key.
Missing counters are separate evidence; aliased states require owner
recovery instead of guessing their counter. The report does not establish
fleet authority, arbitrary-key ACLs, later registry coverage, or generation
write permissions. Revalidation under the cutover barrier remains necessary.
Candidate transport validation shares the production Redis wire operations.
The host declares exact invalidation channels using existing owner constants;
tenant and tenant-locale consumers share one channel but retain separate
recovery obligations. Preparation verifies SUBSCRIBE on the deduplicated
declared channels, drops those temporary subscriptions, and verifies nonce
delivery through a separate random reserved channel. No application event,
local bus publication, owner callback, generation acknowledgement or worker
startup occurs. The probe is bounded by the candidate deadline and reports
point-in-time transport evidence only. Application PUBLISH ACLs, owner
recovery, continuous listener readiness and handoff are not established.
The existing server durable consumers now require successful owner recovery
after SUBSCRIBE before delivering buffered messages. Failed recovery exits
the subscription and the existing supervisor retries with a new connection.
Redis-required tenant and tenant-locale recovery reject local fallback
generation observations as shared authority. These changes strengthen the
serving recovery path used by future cutover; they do not transfer authority
to a candidate or establish an activation receipt.
The value factory, generation store and invalidation transport share one
resolved target allocation, including its policy and Redis client. Their
existing local observations, bus and metrics remain separate from the
target. No mutable target is published yet. A value-cache change must not
redirect authority-bearing rate-limit counters or acquired leases.
Generation catch-up preserves exact Redis signed-64-bit counters without
Lua numeric conversion and does not certify a repair rejected by the local
monotonic observation. Candidate preparation rejects exhausted counters.
Cross-target atomic publication, owner-specific recovery and distributed
subscriber coordination remain open.

## Managed snapshots (2026-12-25)

CacheService can retain bounded decoded values under an owner-fenced key
for repeated reads within a process. The service scopes handles to its
activation revision, blocks access under quiescence and rejects late
results on retirement or replacement. Loader futures may call the same
service, so they retain no admission lease across the load. Retired or
superseded fills are unreachable. The service checks the original hard
deadline in addition to the snapshot TTL. The owner must check its existing
generation before and after use. A snapshot never establishes distributed
authority. This applies to Tenant resolution and language policy. Explicit
independent local caches and distributed backend selection are unchanged.
