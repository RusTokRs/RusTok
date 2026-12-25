# rustok-cache

## Purpose

`rustok-cache` centralizes cache backend lifecycle and failure policy for RusToK. It owns
Redis-backed and in-memory implementations, bounded degraded-mode fallback, anti-stampede
loading, typed/versioned values, atomic compare-and-set, invalidation recovery and cache
operability signals.

## Responsibilities

- Provide `CacheModule` metadata for the runtime registry.
- Own `CacheService`, `CacheBackendOptions`, backend selection and Redis lifecycle.
- Expose count-limited and byte-weighted in-memory backend factories.
- Bound Redis connection and command latency so cache failures cannot indefinitely occupy
  request tasks.
- Keep Redis circuit-breaker configuration centralized at the cache factory boundary.
- Provide cancellation-safe, backend-scoped request coalescing and optional deterministic
  TTL jitter/loader deadlines.
- Provide canonical tenant-aware/versioned cache keys and bounded typed value envelopes.
- Provide bounded stale-while-revalidate coordination and explicit negative caching.
- Provide atomic `CacheBackend::compare_and_set` semantics for local and Redis backends.
- Provide shared namespace generations and token-safe distributed leases.
- Provide bounded in-memory fallback during Redis degradation without treating an ordinary
  Redis miss as permission to return an unrelated stale local value.
- Keep distributed compare-and-set fail-closed when the shared primary is unavailable.
- Surface failed shared invalidation instead of silently acknowledging a potentially stale
  Redis entry.
- Provide validated namespaced invalidation publishing, versioned invalidation payloads and
  generation-gap detection.
- Expose cache health, refresh/generation statistics, invalidation counters and lightweight
  hit/miss/invalidation statistics.

## Backend factories and capacity

HTTP hosts may publish `CacheRuntime` as a typed shared value for module
adapters. It carries the host-owned `CacheService` and deployment environment
for cache key namespaces. A consumer selects its own cache bounds and handles
an absent runtime according to its contract.

`CacheService::backend(prefix, ttl, max_capacity)` and
`CacheService::memory_backend(ttl, max_capacity)` preserve the historical entry-count
capacity contract.

For variable-size serialized documents, use
`CacheService::backend_weighted(prefix, ttl, max_weight_bytes)` or
`CacheService::memory_backend_weighted(ttl, max_weight_bytes)`. Weighted capacity includes
key bytes, payload bytes and per-entry metadata, preventing a small number of oversized
values from bypassing an entry-count limit.

All factories preserve the same `CacheBackend`, instrumentation and compare-and-set contract.
With Redis configured, `backend*` returns Redis primary plus the corresponding bounded
in-memory fallback; otherwise it returns the in-memory backend directly.

Two asymmetries are contractual, not incidental:

- `backend*` prefix physical keys with the current backend generation (`g-<n>:` / `boot-<uuid>:`),
  so `bump_cache_backend_generation` makes a whole namespace unreachable without `SCAN` or
  wildcard deletion. These prefixes are part of the key space in Redis.
- `memory_backend*` return a plain in-memory backend and are **not** generation-aware:
  `bump_cache_backend_generation` has no physical effect on them. Use `backend*` whenever
  namespace rotation must be observable.

A zero TTL or a zero capacity would silently turn a backend into a permanent miss. Factories
apply documented floors (`MIN_CACHE_BACKEND_TTL` = 1 ms, capacity ≥ 1), increment
`rustok_cache_invalid_backend_configuration_total` and log at `error` level, so a
configuration typo is visible instead of silent. `CacheService::load_or_fill` rejects a zero
TTL outright.

Backends are shared per construction identity: prefix, TTL, capacity, weighted/entry mode,
instrumentation and the Redis circuit-breaker policy. Every option that changes the resulting
instance is part of that identity, so two callers get the same backend exactly when they asked for
the same backend — a caller with a stricter breaker policy is never handed a backend built for
another one. Live handles and in-flight constructions reserve the same bounded registry
of identities. At capacity, new identities return a rejected backend whose operations
fail explicitly; no unregistered Redis or fallback instance is created.
`clear_shared_backends` releases only unreferenced entries, not live handles
or active construction reservations. It is not a mode switch.

Both entry-count and byte-weighted deployment-selected backends use one
construction path: registry admission, local capacity policy, Redis primary
and degraded fallback, namespace generation, recovery and instrumentation.
The capacity policy remains part of backend identity. Explicit memory-only
factories stay local and do not participate in deployment-mode switching.

The registry publishes stable managed value-backend handles rather than exposing
concrete targets. All handles share the runtime-owned terminal admission fence.
`retire_value_backends` closes admission and releases registered targets without
invalidating the local bus identity or changing distributed coordination.
Late construction cannot publish, and already admitted I/O may settle against
its old target but cannot acknowledge success after observing retirement.
`quiesce_value_backends` temporarily drains local I/O and construction under an
exclusive, single-owner guard. New construction waits; cancellation or dropping
the guard reopens admission unless retired. Invalidations also wait for the
barrier rather than being rejected on rollback. Terminal retirement wakes
queued callers. Explicit memory-only runtimes can atomically rebuild all
registered value targets via a runtime- and revision-bound prepared candidate;
existing handles and the local bus survive, and old fill/CAS epochs are fenced.
Redis preparation samples the registered value-prefix inventory, probes
short-lived reserved keys in the observed physical namespaces, and reads
unique generation counters without catch-up or observation publication.
The candidate exposes counts of sampled prefixes, reads, missing counters
and aliased prefixes requiring owner recovery. This is not fleet or future
namespace ACL evidence, subscriber readiness, or permission to activate.
The host declares its invalidation channels even in memory mode. Candidate
transport checks exact SUBSCRIBE authorization on the declared channels and
round-trips a nonce over an isolated random probe channel. No application
channel is published to, no local subscriber is notified, and no domain
recovery runs. The report is not evidence of application PUBLISH permission
or of durable listener readiness.
Durable server listeners use the fallible post-subscribe recovery path:
failed owner recovery closes the subscription before buffered messages are
handled. Redis-required tenant and locale recovery reject local-fallback
generation reads instead of acknowledging them as shared authority.
The value factory, generation store and invalidation transport retain the
same resolved target allocation. The generation store's observations and
the local invalidation bus retain their existing identities. The target
is still immutable. Rate-limit counters and acquired leases keep their
coordination authority; changing a value cache must not redirect them.
Generation catch-up preserves exact Redis signed-64-bit counters and does not
certify a repair rejected by a newer local observation.
Redis mode or endpoint changes remain unavailable.
`wait_for_retired_value_backends` waits for admitted backend I/O and construction
futures to settle; the host bounds this wait and records failure on timeout.
Source loaders outside backend I/O are fenced rather than drained. Managed
write epochs include a process-local target activation identity, in addition
to the namespace generation and trust bit. Equal namespace generations on
different targets cannot authorize a write or CAS. This is not a live mode
switch or a guarantee about remote commands after local cancellation.

## Deployment mode

`CacheDeploymentMode` is the startup policy, not an indication of current
connectivity. `CacheService::from_mode` selects its target once.

- `auto` (default): explicit URL, then RUSTOK_REDIS_URL, then REDIS_URL,
  then memory. Existing `from_url` and `from_env` calls retain auto semantics.
- `memory`: no Redis target and no environment lookup; the host rejects
  contradictory explicit URLs and enabled distributed rate limiting.
- `redis`: requires a target (same URL precedence). The host rejects
  missing targets at settings validation; a directly constructed runtime
  with a missing/unusable client remains degraded, not healthy memory.

Redis-backed ordinary values may still use the existing bounded fallback.
Shared invalidation and generation operations with a required but absent
client return errors, never a successful local-only operation. The legacy
Redis status field/metric `url_present` denotes requested Redis, including
explicit Redis mode without a target. Effective settings remain a
memory/Redis projection of the selected runtime, not a live mode editor.
Changing policy or target requires a new runtime/restart.

For the planned operational cutover, `CacheService::prepare_value_backend_target`
prepares a separate, unpublished target using an explicit memory/Redis mode and
a deployment-resolved URL (no environment lookup or admin setting mutation).
One preparation can run at a time per service. A bounded probe exercises
health, binary write/read, atomic CAS and invalidation against the production
Redis primary without fallback, or both local capacity policies in memory
mode. Redis probes use disposable `rustok-cache:activation-probe:<uuid>:<uuid>`
keys with a 30-second TTL; ACLs must permit the relevant value-cache operations
on that prefix. Preparation does not update active metrics, generation state,
invalidation transport or registered handles. Failed preparation leaves the
serving target unchanged. The returned `PreparedCacheTarget` is not activation
authorization or proof of fleet readiness; cross-target activation is not available.

Each invalidation owner calls `cache.invalidations().declare_candidate_channel(channel)`
before admitting its listener, even in memory mode. Shared subscriptions also register
automatically. This process-lifetime, bounded, deduplicated inventory is independent of
live receivers. Preparation rejects a changed inventory rather than returning an
incomplete probe report. Adding a native owner channel does not require editing the
host Cache factory.

## Runtime settings projection

`CacheSettings::for_resolved_target` describes the already selected
CacheService target without consulting the environment again. Its
`None` means memory-only runtime; `for_deployment` retains environment
resolution for deployment input. Client redaction drops malformed URLs
rather than returning unverified raw credentials. The selected runtime
target is not changed by redaction. URL parse diagnostics omit raw input.

## Managed typed snapshots

Use `CacheService::snapshot_cache` for bounded decoded values that depend on
the running service. A caller creates a handle once and shares its clones.
Each handle has a byte budget and TTL. Cache checks the supplied absolute
deadline on hits and fills. For decoded envelopes use the original
`hard_expires_at_unix_ms` and account for `encoded_len` in the weight.
The service scopes keys to its current activation, rejects reads under
quiescence or retirement and discards superseded results. A source loader
may call the same service. Concurrent misses share a single attempt.
`SnapshotError` distinguishes admission or expiry failures from loader errors.

The caller includes the owner generation in the key and verifies it after
the operation. A generation rotation makes earlier fills unreachable.
Eviction alone cannot make a stale owner read safe. Snapshots are for
bounded-staleness data under this contract. Distributed coordination and
reads that require a fresh primary response must use their respective APIs.

Tenant resolution uses one such handle across all profiles. Locale policy
uses the same service with its own TTL and per-tenant invalidation token.
See [host behavior](../../../apps/server/docs/CACHE_STAMPEDE_PROTECTION.md).

## Typed local value storage

The Cache-owned `rustok-cache-embedded` native package is the direct
dependency for owners who need only local primitives. Its `value-cache`
feature supplies weighted values and local tenant version fences; its
separate `admission` feature supplies non-evictable quota/lockout state
without selecting Moka. Runtime-managed snapshots and distributed authority
continue to be selected through the Cache owner runtime. Root compatibility
exports retain the exact same types.

Use `LocalCache<K, V>` for bounded process-local typed values that do not
need serialization or shared Redis storage. It owns the Moka implementation
behind `weighted` (fixed TTL) and `weighted_with_value_ttl` (per-value TTL,
for example positive and negative results). Clones share storage and
coalesced fallible loads; independent instances remain isolated.
Failed loads retain the original typed error and are not cached.
Weight is supplied by the owner, floored at one per entry; capacity and
TTL use the module's minimum bounds. The local API logs degenerate
configuration without participating in CacheService backend counters.

LocalCache is deliberately independent of the configured Redis target.
Neither local eviction nor clearing provides a fence for an in-flight
owner read. The consumer must check its owner generation and readiness
before and after asynchronous access, and rotate that generation before
physical invalidation. Use `CacheService::backend*` and typed envelopes
for values that require Redis/Moka backend selection, shared namespace
generations, and degraded-mode recovery. Use distributed coordination APIs
where the shared primary is authoritative; do not substitute LocalCache.

Channel, Flex field definitions, RBAC permission snapshots and
Marketplace registry catalog/detail caches in the server use this API. Synchronous owner invalidation boundaries can
call `invalidate_all_now` after rotating their admission fence;
`invalidate_all` also awaits pending maintenance. Neither operation drains
in-flight owner loaders. `settle_maintenance` is for eviction/accounting,
not authorization or generation validation.
Storage isolation, coalescing/error, per-value TTL and synchronous-clear
regressions are authored, not executed.

## Fixed-window admission counters

`CacheService::fixed_window_counter` constructs a namespace-scoped
`FixedWindowCounter` for the selected memory or distributed backend. The
window is bounded and rounded to millisecond precision for both backends.
Memory counters retain live identities until their exact deadline and reject
new identities at capacity rather than evicting an existing quota.
Distributed counters use the CacheService-owned Redis primary and atomically
charge a validated count with its remaining lifetime rounded up to seconds.
Clones share the local state or reconnecting distributed connection slot.
Connection acquisition (including contention) and command execution are
individually bounded; errors omit raw backend replies. The hashed v1 key
format and script are preserved.

This is admission coordination, not ordinary cache storage. Redis errors,
invalid results and timeouts fail closed, with no local fallback or
application-level retry of an ambiguous charge. Health checks exercise
creation and increment on a unique short-lived probe. The host owns limit
policy and HTTP/GraphQL responses, not counter storage or SDK connections.
Raw Redis access is crate-private; server Redis dependencies are test-only
for explicit live-fixture probes. Redis retention and failover durability
require deployment guarantees; this API does not prove them. Focused memory,
HTTP boundary and isolated live Redis regressions run independently in CI.

## Atomic compare-and-set

`CacheBackend::compare_and_set(key, expected, value, ttl)` returns an explicit
`CacheCompareAndSetOutcome`:

- `Applied` — the current bytes matched `expected` and the replacement was committed;
- `Mismatch` — the key was absent or held different bytes, so no write occurred.

Backends that cannot provide a real atomic primitive return an error. They must not emulate
CAS using an independent `GET` followed by `SET`.

Operations on the same key are serialized by an exclusive per-key lease that is held for the
whole operation, including the primary round trip: a slow write can never land after a later
invalidation of the same key, while unrelated keys are never blocked. The lock registry holds an
entry only while an operation on that key is in flight, so it cannot grow with key cardinality.
In-memory writes, invalidations and CAS use those same leases. Redis uses one
binary-safe Lua command that compares the stored bytes and performs `PSETEX` or conditional
`DEL`. Circuit-breaker and operation-timeout accounting cover the complete Redis CAS command.
Instrumentation and weighted wrappers delegate the atomic primitive unchanged.

Fallback CAS is intentionally stricter than ordinary degraded writes: the shared primary is
authoritative. If Redis is unavailable, CAS returns an error and does not acknowledge a
process-local replacement. After `Applied`, the local mirror is updated; after `Mismatch`, an
old local mirror is invalidated.

## Canonical keys and typed envelopes

`CacheKeyBuilder` creates keys in the shape
`service:environment:tenant-or-global:domain:schema-version:resource:identity`. Fixed
namespace components are validated. Dynamic identities remain readable only when short and
safe; otherwise they become a SHA-256 digest. Complete keys are capped at 512 bytes, while
individual and aggregate source inputs are bounded before hashing or joining.

`CacheEnvelope<T>` uses a versioned Postcard wire format and records:

- cache envelope format version;
- domain schema version;
- generation timestamp;
- optional source revision;
- optional soft and hard expiration boundaries;
- typed payload.

Encoding first measures the serialized envelope without allocating the full output and then
writes through a bounded writer. Decoding rejects oversized input before deserialization.
Schema mismatch, unsupported format and invalid expiration ordering are explicit errors.

`CacheService::load_enveloped_or_fill` combines the envelope with coalesced loading. It
invalidates corrupted, schema-incompatible and hard-expired values before reload. A value
between soft and hard expiry is returned as `Stale` rather than silently treated as fresh.

## Fallback and consistency semantics

Writes are retained in the local fallback before the Redis write is attempted. If the Redis
write fails, a bounded marker with the same TTL records that the local value is authoritative
for degraded operation. After Redis reconnects:

- a Redis hit wins and clears the degraded marker;
- a Redis miss may serve local data only while a matching degraded-write marker is alive;
- an ordinary Redis miss never returns a previously mirrored local value;
- a successful shared write clears the marker;
- invalidation always clears local state and returns an error when Redis deletion fails;
- compare-and-set requires a successful shared-primary atomic operation;
- when the retained-invalidation tracker saturates, every read and write fails closed with an
  explicit error instead of serving possibly-stale bytes.

Fail-closed state is left through `CacheBackend::reconcile_local_state()` (implemented by the
fallback backend and forwarded by every wrapper, aggregated by
`CacheService::reconcile_local_state()`). Reconciliation first proves shared-primary health and
then replays every retained invalidation; degraded-write markers are dropped rather than replayed
because a newer cross-instance write may exist. The service performs this reconciliation on the
same `PING` that drives `redis_status()`, so a healthy shared primary is always accompanied by a
reconciled local layer.

The last two rules are deliberate: callers must not report successful mutation or
invalidation while a stale shared entry may still exist on another process.

## Redis timing and TTL guarantees

Redis backend construction, GET, SET, CAS, DEL and PING are bounded by an operation timeout.
Service-level health checks, pub/sub setup/subscription, generation operations, distributed
lease operations and invalidation PUBLISH are bounded as well.

Redis TTL uses millisecond precision. Positive sub-millisecond durations are rounded up to
one millisecond; a zero TTL performs immediate invalidation instead of issuing an invalid
`PX 0`/`EX 0` command. For CAS, zero TTL performs a conditional deletion.

## Anti-stampede, avalanche and stale refresh

`CacheService::load_or_fill` coalesces only callers sharing both the same backend instance
and cache key. Identical keys belonging to different namespaces/backends do not block one
another. Gate leases are released on success, loader/storage error and future cancellation,
so cancelled tasks cannot leak in-flight keys indefinitely. Raw keys and the number of unique
in-flight gates are bounded. A generation-aware fill captures the write epoch
before the source loader runs; a namespace change rejects the fill rather than
publishing its bytes in a newer namespace. Direct writes and CAS are bound to
the namespace selected at admission and never replay into another generation.
Background refresh carries the epoch of its observed bytes in addition to
the expected bytes. An old epoch cannot authorize a CAS even when a newer
namespace contains identical bytes. This is a local observed-generation
fence, not proof of instantaneous fleet-wide invalidation.

`CacheService::load_or_fill_with_policy` adds:

- deterministic TTL jitter for `(namespace, key)`: the configured TTL is shortened by at most
  `jitter_percent` (bounded to 50%), so the effective TTL stays inside `[ttl · (1 - p), ttl]` and
  never exceeds the configured maximum;
- an optional deadline around the leader's source-of-truth loader.

The jitter is stable rather than random, so retries and tests produce the same expiry while
large namespaces avoid synchronized expiration.

`CacheRefreshCoordinator` implements bounded stale-while-revalidate:

- stale values are returned until hard expiry;
- refresh identity is `(backend, key)`;
- empty and oversized keys are rejected before permit or map allocation;
- duplicate refreshes are coalesced;
- a semaphore caps total process-local refresh concurrency;
- the exact stale envelope bytes become the CAS expectation;
- a concurrent replacement or invalidation produces `Mismatch` and wins;
- failed refreshes leave the stale value untouched;
- `CacheRefreshSchedule` distinguishes `Fresh` (fresh hit), `Filled` (synchronous load) and the
  scheduled outcomes (`Spawned`, `AlreadyRunning`, `AtCapacity`, `InvalidKey`,
  `RuntimeUnavailable`), so refresh-hit rate is measurable;
- metrics expose started, completed, failed, deduplicated, saturated and rejected work;
- the refreshed envelope is validated against the clock read *after* the loader returns, and the
  stored TTL is clamped to the envelope's own hard expiry (`CacheRefreshClock::System` in
  production, `CacheRefreshClock::Fixed` for deterministic hosts/tests).

For loaders whose cross-instance amplification justifies a distributed lock,
`try_acquire_distributed_lease` uses Redis `SET NX PX` with a UUID ownership token. Lease
extension and release use compare-and-PEXPIRE/delete Lua scripts, preventing one process
from modifying a lock that expired and was acquired by another owner.

## Negative caching

`NegativeCachePolicy` requires a non-zero schema version, a bounded positive TTL and an
encoded-size limit. Only explicitly classified stable domain negatives are stored through
`store_negative`; transport failures, dependency errors and timeouts cannot be implicitly
converted into cached not-found responses.

Negative entries use typed versioned envelopes. Corrupted, schema-incompatible and
hard-expired entries are invalidated and treated as misses. Deterministic TTL jitter can be
used for high-cardinality negative namespaces.

## Namespace generations and invalidation recovery

`CacheNamespaceGenerationStore` exposes a shared Redis generation counter and a bounded
local fallback snapshot. Cache keys can include `generation.key_component()`. Bumping the
counter makes all previous-generation keys unreachable without `SCAN`, wildcard deletion or
a large invalidation fan-out.

When Redis is configured, a failed bump is returned as an error: a local-only increment is
never acknowledged as cross-instance invalidation. If the `INCR` succeeded but the local
snapshot could not be updated, the bump reports
`CacheGenerationError::SharedBumpAppliedLocalLag { generation, detail }` — the shared counter has
already moved, so a retry would rotate the namespace twice; re-`read()` instead.

Reads may fall back to the last locally observed generation during Redis degradation and expose
that source explicitly. A shared counter *below* a trusted local observation means shared state
was lost (for example a Redis restart without persistence); the store heals it with an atomic
"advance only" script, reports the healed value as `SharedRedis` and counts the outcome in
`rustok_cache_generation_shared_catch_up_writes_total` /
`..._failures_total`. Only when the catch-up cannot be written does the namespace stay divergent
(`LocalFallback` plus a warning). Trusted snapshots are not evicted; new namespaces fail closed
after the configured process capacity.

With the `redis-cache` feature enabled,
`CacheInvalidationService::consume_subscription(channel, handler)` owns bounded Redis
pub/sub connection/subscription setup for one channel and invokes the supplied handler for
each valid invalidation message. `CacheInvalidationMessage::try_new` validates and bounds
messages before publish.

`CacheService::redis_status()` reports configuration, client initialization and transport
connectivity separately, and keeps recovery outcomes in dedicated fields:

- `connectivity_healthy` — the `PING` succeeded (pure transport signal);
- `generation_recovery_pending` — backend generations that still need a trusted shared snapshot;
- `recovery_error` — why local-state reconciliation or generation recovery failed although Redis
  answered.

`is_healthy()` (module readiness) requires reachability **and** completed recovery;
`is_connectivity_healthy()` is the diagnostic view that ignores recovery. The gauges
`rustok_cache_redis_generation_recovery_pending` and `..._failed` expose the difference, so
"Redis is down" never gets confused with "Redis is up but recovery is incomplete".

`CacheHealthReport` — the `health()` snapshot consumed by host readiness, GraphQL `cacheHealth`
and the admin panel — carries the same two views: `is_connected()` is transport reachability and
`is_healthy()` is the readiness predicate above (`redis_recovery_pending == 0` and
`redis_recovery_error.is_none()`). Both readiness paths therefore answer the same question for the
same process; previously `CacheHealthReport::is_healthy()` reported connectivity only, so a
recovery backlog read as healthy at the HTTP readiness probe and unhealthy in `CacheModule`'s
health. The `rustok_cache_redis_healthy` gauge stays a connectivity signal on purpose — readiness is
already exported by `rustok_cache_redis_degraded`.

Redis pub/sub remains an at-most-once, best-effort transport: messages published while a
subscriber is disconnected are not replayed. Domain listeners must retain retry/health
telemetry and use fail-safe recovery when they detect a gap. For example, the field-definition
cache clears all entries when its event receiver reports lag.

For domains with a durable outbox/event sequence, `VersionedCacheInvalidation` carries that
monotonic generation and `BoundedCacheInvalidationGapTracker` classifies unverified-first,
in-order, duplicate, stale and gap observations. An unseeded first event requires recovery;
`seed()` accepts a persisted consumer offset. A detected gap also requires namespace recovery
before later entries are trusted. The tracker is the single owner of that invariant: it is
bounded by `DEFAULT_MAX_TRACKED_INVALIDATION_CHANNELS` and there is no second unbounded variant.

`VersionedCacheInvalidation::to_message` validates its payload through the transport
constructor, and the transport (`CacheInvalidationMessage::{try_new, validate}`) is the single
owner of the channel/key byte limits (`MAX_CACHE_INVALIDATION_CHANNEL_BYTES`,
`MAX_CACHE_INVALIDATION_KEY_BYTES`). A payload the transport would reject can therefore never be
reported as successfully built.

`CacheInvalidationService::publish` and `CacheService::publish_invalidation` return a `Result`:
an invalid message yields `CacheInvalidationError::InvalidMessage`, and a configured-but-failing
Redis publish yields `CacheInvalidationError::SharedTransport { local_subscribers, detail }`
after local fan-out was attempted. Memory-only mode is not an error. Use
`outcome.is_local_only()` and `outcome.local_delivery_missing()` rather than inspecting
the configured backend. Local receipts count matching channel and wildcard receivers,
not proof of applied invalidation; the canonical listener readiness gate remains necessary.
`publish_durable` propagates the same failure as `DurableCacheInvalidationError::Transport`, so a
domain cannot advance a generation and believe the fleet was notified. Publishing reuses one
lazy `ConnectionManager` instead of opening a TCP connection per message.

A local-only bump (no Redis configured) is deliberately process-local: it is never announced to
other instances, and a mixed deployment (some instances without Redis) must not rely on
`bump_cache_backend_generation` for cross-instance coordination. When Redis is configured and
`INCR` succeeded but the local snapshot could not be updated, the call reports the failure while
the shared counter already moved; a blind retry rotates twice, so callers should re-`read()` the
generation before retrying.

## Settings and admin surface

`CacheSettings` is the canonical settings document: it owns the effective-target resolution
(`resolved_url()`: explicit `redis_url`, then the structured host/port/database fields),
validation (scheme `redis`/`rediss`, host presence, database range, mode ↔ target agreement),
client redaction (both the password field and the password inside the URL) and merge-back of a
redacted document (`merge_with_existing` / `preserve_url_password`, which restores a password only
when the incoming document still points at the same target, `same_redis_target`).

The structured fields are validated as a *target*, not as loose values: `redis_host` must compose
into a usable URL, and a host that cannot be written leaves `resolved_url()` empty instead of
falling back to the `redis://localhost` composition base, so a document can never describe one Redis
while the runtime connects to another. `validate()` reports that document as invalid.

Removing credentials is a single crate decision with two entry points:
`redis_url_without_password` (client-facing redaction — an ACL username is not a secret, the
password always is) and `redis_url_without_credentials` (stored mirrors and target signatures).
Both fail closed: when the setter refuses, they return an empty URL rather than a URL that still
carries the secret. `redis_url_has_password` is the predicate that decides whether a document needs
rewriting at all, so a password-free URL is returned byte-for-byte as stored instead of being
canonicalised. The host settings service uses them instead of its own `url` manipulation.

A password belongs to a **target**, not to a document: scheme, host, port, database and username
decide whether a stored secret may be restored, and the password itself never does. A document that
moved to another target is merged with no secret at all, and `REDACTED_SECRET` is never treated as a
credential — `has_password()` ignores the mask inside the URL as well as in the field, and merge-back
strips a mask it cannot replace with a real secret. The host settings service merges the raw JSON row
through the same rule (`rustok_cache::same_redis_target`), so the two merge paths cannot disagree.

The **Redis target is deployment configuration**: the runtime resolves it once at startup
(`settings` file → `RUSTOK_REDIS_URL` → `REDIS_URL`, resolved by `resolve_redis_url`). The host
settings service therefore reports the deployment-resolved document for the `cache` category and
rejects a write that would redirect it, instead of persisting a value that nothing reads.

The cache admin server functions are real adapters, not fixtures: Redis health comes from the
runtime `CacheService` published in the host context, and settings are read/persisted through
`CacheSettingsAdminPort` (implemented by the host settings service).

Both the native server functions and the GraphQL resolvers they stand in for evaluate **one**
authority rule, `rustok_api::authorizes_host_or_permission`: a caller is allowed when its
permission snapshot carries the required settings permission (`settings:read` for diagnostics and
the settings document, `settings:manage` for a write) **or** when the request carries host-global
authority of the matching level. The rule also owns the request-scoped host authority
(`rustok_api::{with_host_authority_scope, current_host_authority}`), so no transport can invent a
second, stricter-or-looser check; tenant scoping is enforced separately on both paths.

## Interactions

- Owns the [`rustok-cache-ports`](ports/README.md) backend contract. Consumers import the port directly.
- Uses Core for module contracts and the in-memory backend implementation.
- Used by `apps/server` to build tenant, RBAC and other runtime caches.
- Publishes a narrow admin surface (`admin/`: cache health plus the `cache` settings document)
  and no RBAC vocabulary of its own. Access is decided by the host contract
  (`rustok_api::authorizes_host_or_permission`: `settings:read`/`settings:manage` inside the tenant
  scope, or the matching host-global authority) and evaluated identically by the GraphQL and
  native transports.

## Entry points

- `CacheModule` / `CacheService`
- `CacheBackend` / `CacheCompareAndSetOutcome`
- `CacheService::backend` / `backend_weighted`
- `CacheService::memory_backend` / `memory_backend_weighted`
- `CacheService::load_or_fill` / `load_or_fill_with_policy`
- `CacheService::load_enveloped_or_fill`
- `CacheService::load_enveloped_stale_while_revalidate`
- `CacheKeyBuilder`
- `CacheEnvelope<T>` / `TypedCacheLoadResult<T>`
- `CacheLoadPolicy` / `CacheTtlPolicy`
- `CacheRefreshCoordinator` / `StaleWhileRevalidateResult<T>`
- `NegativeCachePolicy` / `NegativeCacheEntry<T>`
- `CacheNamespaceGenerationStore` / `CacheNamespaceGeneration`
- `CacheLeaseOptions` / `CacheLeaseOutcome` / `DistributedCacheLease`
- `CacheInvalidationMessage` / `VersionedCacheInvalidation`
- `BoundedCacheInvalidationGapTracker` / `CacheInvalidationObservation`
- `CacheInvalidationService` / `LocalCacheInvalidationSubscription`
- `CacheGenerationStats` / `CacheGenerationError`
- `CacheHealthReport` / `CacheBackendOptions`
- `CacheService::redis_status` / `RedisCacheStatus`
- `CacheSettings` / `CacheSettingsAdminPort` / `SharedCacheSettingsAdmin`
- `CacheService::reconcile_local_state` / `CacheBackend::reconcile_local_state`

## Verification

Source changes are not a substitute for compiled and live-service evidence. Run:

```bash
cargo fmt --all -- --check
cargo check -p rustok-core --lib
cargo check -p rustok-cache --lib
cargo check -p rustok-server --lib
cargo test -p rustok-core cache --lib
cargo test -p rustok-cache --lib
cargo test -p rustok-server --test cache_architecture_guard --test tenant_cache_architecture_guard
cargo clippy -p rustok-core --lib -- -D warnings
cargo clippy -p rustok-cache --lib -- -D warnings
cargo clippy -p rustok-server --lib -- -D warnings
cargo xtask module validate cache
cargo xtask module test cache
```

For the ignored Redis integration gate:

```bash
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379 \
  cargo test -p rustok-cache -- --ignored --nocapture
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379 \
  cargo test -p rustok-core cache -- --ignored --nocapture
```

The focused cache workflow runs formatting, compile, targeted tests, Clippy, module gates and
isolated Redis 7 integration tests. Do not claim atomic CAS verified until those jobs complete.

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Platform docs index](../../../docs/index.md)
