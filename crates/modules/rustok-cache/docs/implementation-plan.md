# Implementation plan for `rustok-cache`

## Source of truth

This file is the canonical live implementation plan for the cache capability. It contains the
current contract, source-complete work and the remaining verification or implementation backlog.
Completed execution history does not belong here.

- `[x]` means the contract exists in `main` and is protected by a regression test or source guard.
- `[ ]` means implementation or verification is still required.
- Source-complete work is not **compiled verified** until the targeted Rust gate passes on the same
  revision.
- Redis-dependent work is not **live verified** until the isolated Redis scenarios pass on that
  revision.
- Domain-specific cache identity and recovery stay in the owner module plan. This plan coordinates
  the reusable capability and host adoption only.

Last reconciled with `main`: 2026-10-06 (base SHA `6d667cdf1a2a2434a04b548ff46190e0882c9dc7`).

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `in_progress`
- Structural shape: `core_transport_ui`
- Evidence:
  - the module-owned Next admin package exposes cache health through its own
    GraphQL API and UI boundary;
  - the client-safe shell registration entrypoint is separated from server
    page exports, and the client status component consumes the host
    `@rustok/next-fluent` provider;
  - live browser and backend transport parity evidence remains required.
- Last verified at (UTC): 2026-07-29
- Owner: Cache module maintainers

## Scope

- `rustok-cache` owns backend selection, Redis lifecycle/timeouts, bounded memory policy, degraded
  fallback semantics, typed envelopes, loading/refresh/lease primitives, invalidation transport,
  generation helpers and capability metrics.
- `apps/server` owns host cache instances, worker startup/supervision and readiness aggregation.
- Domain modules own cache keys, source-of-truth recovery, durable generation/cursor allocation and
  classification of stable negative results.
- Redis PubSub is an at-most-once fast path. Durable convergence requires a database generation,
  transactional outbox record or persisted stream offset owned by the affected domain.

## Selected native local capabilities (2026-12-25)

The co-located `embedded/` package publishes the existing independent
process-local primitives without the Cache runtime, Redis or database
implementation. `value-cache` selects weighted/coalesced `LocalCache` and
bounded tenant version tokens; `admission` selects the non-evictable bounded
state used by Security rate limits and lockouts. The admission feature does
not enable Moka. The original three implementations were moved byte-for-byte;
window normalization and reset rounding are shared by the native and runtime
counters. Existing Cache-root exports are identity-preserving re-exports.

Managed `SnapshotCache`, backend generation and admission lifecycle,
distributed counters, invalidation, Redis monitoring and recovery stay with
the Cache runtime. SEO selects only the value-cache feature, Security only
admission; their locked normal/build graphs exclude the Cache owner runtime.
Security still has an unrelated transitive Moka dependency through Core, not
through Cache admission. Two refreshed CodeGraph passes resolve 12 LocalCache references, five local
version references and four local admission references. Generic calls were
corroborated in source. Seven independent value-cache and five admission-only
tests passed, as did two managed snapshot and three root counter tests, eleven
Security rate/lockout tests and seven SEO redirect cache regressions. All 34
cache architecture invariants and host boundary guards passed. Redis/live
authority evidence remains governed by the existing gates.

## Current state

### 1. Redis, TTL and backend correctness

- [x] Use Redis `PX` millisecond expiry; zero TTL deletes immediately and positive sub-millisecond
  TTL rounds up to one millisecond.
- [x] Bound connection creation, commands, health checks, PUBLISH and subscription setup with
  timeouts that participate in circuit-breaker accounting.
- [x] Reuse the `CacheService` Redis client in all shared backend factories.
- [x] Clamp canonical shared-client Redis TTL arguments to the signed Redis range.
- [x] Remove legacy URL-owned Redis/fallback implementations and public exports from `rustok-core`;
  retain only an empty compatibility feature for existing workspace commands.
- [x] Initialize shared Redis connection managers lazily inside the operation timeout and circuit
  breaker, so a valid Redis URL with Redis unavailable at startup remains visibly degraded, keeps a
  bounded local fallback and reconnects through the existing backend after Redis returns.
- [x] Bind generic backend-generation recovery to the clone-shared `CacheService` identity. Unique
  untrusted boot namespaces recover only from `SharedRedis`; cross-service prefix collisions fail
  closed, while aliased states remain owned by domain-specific durable recovery.
- [x] Recover registered unique backend generations from the production Redis status probe in a
  bounded parallel batch, keeping Redis readiness degraded on read, regression or pending-batch
  failure.
- [x] Retain Redis 7 `CLIENT PAUSE` evidence proving the shared two-second operation deadline,
  immediate circuit-open rejection and successful half-open recovery after the latency clears.
- [x] Retain a self-hosted Redis fixture that drives one shared backend and connection manager through
  two stop/start cycles, requires fast open-circuit rejection on each outage and verifies health plus
  cache operations after each recovery.
- [x] Retain an ignored isolated startup-outage scenario that creates the production backend before
  Redis starts, serves a bounded local write, recovers through `CacheService::redis_status()`, trusts
  shared generation zero and writes through the recovered `g-0` Redis namespace.

### 2. Bounded degraded fallback

- [x] Keep local fallback capacity bounded by entries or byte weight, including key and metadata
  overhead.
- [x] Prefer a marked local outage write over an older Redis value only for the marker’s bounded TTL.
- [x] Never serve an ordinary mirrored local value for a healthy Redis miss.
- [x] Warm local fallback after a successful shared-primary read.
- [x] Use pending-delete tombstones so a failed Redis invalidation cannot immediately resurrect an
  older shared value while tracker capacity remains available.
- [x] Fail closed for fallback CAS while the shared primary is unavailable.
- [x] Keep Redis degradation visible to health/readiness while eligible reads use bounded fallback.
- [x] Retain a unit scenario where shared health is degraded while an eligible bounded local write is
  still served.
- [x] Keep one atomic core memory backend and one canonical degradation-aware shared fallback in
  `rustok-cache`, preventing semantic drift between duplicate implementations.

### 3. Stampede, refresh and leases

- [x] Coalesce `load_or_fill` by backend identity and bounded key, with a second read under the gate.
- [x] Bound unique in-flight gates and loader duration; release gates on error, panic or cancellation.
- [x] Apply deterministic TTL jitter that never extends the configured maximum TTL.
- [x] Provide bounded stale-while-revalidate coordination with cancellation-safe terminal metrics.
- [x] Provide token-owned Redis leases with compare-and-release/extend scripts.
- [x] Record bounded loader, refresh, lease and saturation metrics.

### 4. Keys, envelopes and negative results

- [x] Build canonical service/environment/scope/domain/schema/resource keys.
- [x] Reject oversized aggregate identity input before SHA-256 hashing.
- [x] Encode typed Postcard envelopes with format, schema, source and freshness metadata.
- [x] Bound encoded output before allocation/write and invalidate corrupt, incompatible or expired
  entries before reload.
- [x] Support explicit negative-cache policy with an independent TTL, schema namespace and byte
  ceiling.
- [x] Cache only owner-classified stable negative results.

### 5. Atomic publication and CAS

- [x] Expose explicit `Applied` and `Mismatch` outcomes.
- [x] Couple local comparison and mutation in one Moka `and_compute_with` operation; missing or
  expired values remain `Mismatch` and cannot be revived.
- [x] Use binary-safe Lua compare-and-write for Redis.
- [x] Delegate CAS through fallback, weighted and observability wrappers without weakening atomicity.
- [x] Publish stale refresh results through CAS and treat mismatch as a newer authoritative value.
- [x] Wire the permanent compiled gate to the full local CAS integration suite: exactly-one-winner
  contention, expired-entry non-revival, capacity eviction non-revival and 128 invalidate/CAS races.
- [x] Retain isolated Redis source evidence for binary-safe mismatch, applied replacement and
  conditional delete, plus a self-hosted outage scenario where primary CAS errors without changing
  the local mirror, CAS rejects an unsynchronized degraded write, and recovery restores shared CAS.

### 6. Durable invalidation primitives

- [x] Validate bounded versioned invalidation payloads with caller-owned monotonic generations.
- [x] Distinguish in-order, duplicate/stale, unverified-first and gap observations.
- [x] Advance applied/recovery offsets only after the owner action succeeds.
- [x] Bound tracked channels, process gates and trusted generation snapshots.
- [x] Rotate shared namespaces through Redis `INCR` without `SCAN` or wildcard deletion.
- [x] Reject shared generation read/bump failure and regression rather than acknowledging locally.

### 7. Active host cache adoption

- [x] Tenant resolution uses weighted positive/negative backends, canonical keys, typed values,
  coalescing and durable tenant generation recovery.
- [x] Tenant locale uses a byte-weighted process cache plus exact/wildcard durable tenant-generation
  recovery, supervised local/Redis/reconcile workers and critical recovery readiness. Source tests
  use two actual serving contexts to cover exact and wildcard value refresh, deterministic local
  listener lag, a completely missed PubSub publication, Redis reconnect after shared-generation
  loss, fail-closed regression, explicit epoch restoration and delivery of the next `N+1` event.
  Every event validates the durable epoch before cache mutation or tracker acknowledgement. If the
  durable epoch is already beyond an otherwise in-order exact event, the listener performs a
  namespace-wide recovery and records the durable offset instead of applying only that tenant key.
- [x] Marketplace list/detail caches are byte-weighted, hashed, response-bounded and single-flight;
  detail negatives use a short independent TTL.
- [x] Channel cache is byte-weighted with hashed request facts, bounded monotonic tenant versions,
  trigger-backed database generation reserved with every channel-table mutation, local/Redis fast
  publication, five-second database reconciliation, atomic namespace rollover, critical worker
  guardrails and fail-safe cache bypass on allocator exhaustion. Source tests cover SQLite replica
  readers, two independent server runtimes without Redis, deterministic local broadcast lag,
  combined listener-lag/readiness/Axum-value recovery without replacement publication, PostgreSQL
  commit/rollback/concurrency/replay, live Redis remote readiness, remote Axum resolved-value
  refresh, completely missed-publication polling, database generation-state loss/recovery,
  generation regression and self-hosted Redis restart/reconnect across existing replicas.
- [x] RBAC permissions use weighted typed identity, bounded striped epochs and database-backed durable
  generation recovery.
- [x] SEO redirects reconcile from transactionally persisted rows with a bounded `(created_at, id)`
  cursor, indexed paging, seed-before-clear startup and critical worker readiness. Two-replica source
  evidence covers exact tenant invalidation, multi-page catch-up, out-of-order count/cursor gap
  recovery, database outage/restart recovery and terminal isolation of one worker while the other
  remains ready.
- [x] Flex field-definition cache is byte-weighted, keeps exact local EventBus invalidation as a fast
  path and advances one transaction-local singleton generation from user/product/order/topic table
  triggers. Source tests cover all four SQLite owner triggers with reorder, soft delete, rollback,
  delete and replay; PostgreSQL statement triggers with an independent replica, rollback and two
  concurrent mutations; and two independent server caches across startup, advancement, database
  outage/recovery and generation regression. Database error or regression clears cached schemas,
  readiness remains failed, and the supervisor recovers only after a monotonic durable generation.
- [x] Rate-limit memory counters are entry-bounded; Redis identities are hashed and fail closed when
  the selected distributed backend is unavailable.
- [x] Rate-limit maintenance exits when its task owns the final limiter reference, preventing orphan
  cache retention after runtime teardown.
- [x] Redis status, channel, field-definition, tenant-locale, RBAC and SEO workers expose terminal
  lifecycle through runtime guardrails/readiness.

The detailed active-cache contract is maintained in
[`host-cache-inventory.md`](./host-cache-inventory.md).

### 8. Operations and regression guards

- [x] Maintain one permanent path-scoped `Cache hardening` workflow covering format,
  core/cache/channel/Flex-owner/server compilation, regression/architecture tests, Clippy, module
  validation, PostgreSQL 17 channel/Flex generation evidence and isolated Redis 7 jobs.
- [x] Include the complete `rustok-core` subtree in the workflow path scope so source, tests and
  manifest changes cannot bypass cache verification.
- [x] Maintain a second path-scoped feature-matrix workflow that compiles, tests and runs Clippy over
  every `rustok-cache` target with default Redis features disabled; Redis-only integration targets
  declare Cargo `required-features` explicitly.
- [x] Guard lazy Redis connection recovery, service-owner generation binding, factory wrapper order,
  Redis-status recovery wiring, monitor-path live evidence and memory-only feature boundaries from
  accidental removal.
- [x] Guard the channel workflow path scope, Channel/Flex Clippy commands, PostgreSQL job, full
  non-ignored resolved-value suite, combined lag/value lib test, live Redis readiness/resolved-value
  commands, self-hosted Redis restart setup and durable recovery sources from accidental removal.
- [x] Guard tenant-locale path scope, compiled and ignored Redis commands, exact/wildcard value,
  durable-ahead namespace recovery, deterministic lag, missed publication, shared-state
  loss/restoration, critical readiness and durable-before-apply ordering from accidental removal.
- [x] Guard SEO transaction ordering, cursor index, seed-before-clear readiness, exact/multi-page/gap
  and database outage recovery, terminal-worker isolation and permanent workflow execution from
  accidental removal.
- [x] Guard Flex SQLite/PostgreSQL test paths and commands, all four owner mutation classes,
  two-replica outage/regression recovery, clear-before-ack ordering and critical `is_ready()` wiring
  from accidental removal.
- [x] Guard live Redis latency/circuit and two-restart scenarios plus the production
  timeout/open-circuit markers from accidental removal.
- [x] Guard the full local CAS command and expiry, eviction, contention and invalidation-race test
  names from accidental narrowing.
- [x] Guard binary-safe live Redis CAS, self-hosted fallback outage/recovery, unsynchronized mutation
  rejection and both isolated workflow commands from accidental removal.
- [x] Guard removal of legacy Redis/fallback definitions and root/prelude exports from accidental
  reintroduction.
- [x] Guard Redis, generation, PubSub, refresh and CAS Prometheus alert metric names in
  `tests/alert_rules_guard.rs`.
- [x] Publish operational alerts for Redis degradation, generation bump failure, PubSub failure,
  refresh saturation, CAS failure, skipped event messages and repeated worker restarts.
- [x] Publish incident response, gap recovery and safe capacity/TTL tuning guidance in
  [`operations.md`](./operations.md).
- [x] Keep host ownership and cross-replica consistency decisions documented in owner plans instead
  of duplicating domain policy here.

## Settings read performance

Work for the [settings plan](../../../../docs/architecture/settings.md#settings-implementation-plan).
Keep the [shared library](../../../libs/rustok-settings/docs/implementation-plan.md)
free of cache clients. Each owner consumes the existing Cache capability.

- [ ] Record an uncached baseline before adding a cache. Classify every read
  as deployment state, authoritative transaction input or a projection with
  a documented staleness budget. Reuse values within one operation. Cache only
  measured repeated reads in the last category. Keep bootstrap independent
  of settings reads, including Cache's own deployment selection.
  The [SQLite baseline](../../../../docs/architecture/settings.md#inventory-and-baseline-evidence)
  includes the Cache audit revision lookup. Replica and transport measurements
  remain open.
- [ ] For bounded local projections, verify the [managed snapshot contract](../../../../DECISIONS/2026-12-12-managed-value-cache-lifecycle.md#managed-snapshots-2026-12-25)
  on the implementation revision. Reuse one handle per owner with explicit
  byte budget, hard expiry and coalesced loads. Include tenant, owner, value
  identity, relevant locale/channel and owner generation. Recheck generation
  after a fill. Never use a snapshot to authorize access or validate a write.
- [ ] Separate owner settings changes from lifecycle and grant transitions.
  Trace [platform settings events](../../../../apps/server/src/services/tenant_cache_generation.rs)
  before narrowing invalidations. Verify no eviction of unrelated tenant
  state on a read or audit-only change. Test rollback, an edit during a fill,
  duplicate and missed events, cold restart, lost backend and reconnect.
  For multiple replicas prove convergence within the declared budget or
  bypass caching for that operation. Local memory alone cannot invalidate peers.
- [ ] Reconcile the [manifest](../rustok-module.toml), active deployment
  projection and audit mirror with the Cache screens. Show source, active
  backend and restart behavior. Eliminate ineffective credential and target
  edits. Review retained secrets and rotation. Keep any justified audit write
  explicit, credential-free and revision checked. This work does not activate
  [administrative switching](#administrative-backend-switching-proposed-not-implemented).
- [ ] Test both Admin clients against native and GraphQL authority rules.
  Separate diagnostics from editing. Surface invalid JSON and unavailable
  data without manufacturing defaults or enabling save.

Record the same build, load, tenant cardinality and time window before and
after each adoption. Run single-tenant and multi-tenant cases with memory
only first. Run the configured shared backend separately. Capture SQL, cache
and RPC counts, hit rate, p50/p95 latency, evictions and invalidation delay.

| Scenario | Acceptance |
| --- | --- |
| Idle, login, unrelated route and sidebar | Zero additional settings polling, per-module loads or additional tenant selection calls from the feature |
| Cold owner read and concurrent misses | One bounded load per key and generation within the process. No query per field |
| Eligible warm local hit | Zero settings SQL and zero remote settings calls, with current access checks still enforced |
| Update and grant withdrawal | Stale fills cannot restore earlier state. Unaffected tenants remain usable |

## Milestones

### P0. Compiled verification

- [ ] Run the permanent `Cache hardening` and `Cache feature matrix` workflows on one reconciled
  `main` revision.
- [ ] Fix every cache-specific format, compile, test or Clippy failure found by those runs.
- [ ] Record the verified revision and job results here without copying raw logs.

### P0. Live and failure-recovery evidence

- [ ] Execute the source-complete channel SQLite reader, two-server-runtime, listener-lag/value,
  resolved-value, PostgreSQL 17, live Redis, latency/circuit and repeated self-hosted Redis restart
  jobs on the same revision and record their results.
- [ ] Run ignored `rustok-cache` suites against isolated Redis 7, including startup outage → status
  monitor recovery → trusted `g-0` namespace publication.
- [ ] Execute and record the source-complete exact/wildcard tenant-locale, durable-ahead recovery,
  listener-lag, missed-publication, Redis state-loss/restoration and critical-readiness scenarios.
- [ ] Execute and record the source-complete Flex SQLite owner matrix, PostgreSQL
  transaction/concurrency/replay and two-replica startup/outage/regression recovery scenarios.
- [ ] Execute and record the source-complete SEO seed-before-clear, exact tenant, multi-page,
  count/cursor-gap, database outage/recovery and terminal-worker scenarios across two replicas.
- [ ] Execute and record the source-complete binary-safe Redis CAS and self-hosted fail-closed fallback
  CAS outage/recovery scenarios.
- [ ] Execute and record the source-complete degraded-health plus eligible-local-read scenario.

### P1. Fail-closed pending-invalidation saturation

- [x] When a Redis invalidation fails after the bounded tombstone tracker reaches capacity, enter an
  explicit fail-closed recovery state instead of leaving the new key untracked. Health/readiness must
  remain degraded, reads must not return shared values that may be stale, and recovery must require a
  deliberate namespace or owner-source reconciliation step.
- [x] Add regression coverage proving that a second failed invalidation at capacity cannot become a
  stale Redis hit after the primary recovers.

### P2. Logical-consistency pass (2026-10-27)

Source-complete; every item is covered by a regression test in this crate or `apps/server`.
None of these are claimed as compiled or live verified until the P0 evidence steps pass.

- [x] Fail-closed fallback state has an owner-provided exit: `CacheBackend::reconcile_local_state`
  (defaulted on the trait), forwarded by every wrapper (`GenerationAwareCacheBackend`,
  `GenerationRecoveryHealthBackend`, `ObservedCacheBackend`, `DegradationAwareFallbackBackend`,
  `InstrumentedCacheBackend`), aggregated by
  `CacheService::reconcile_local_state()` and executed on the same successful `PING` that drives
  `redis_status()`. Saturation now fails closed on the write path as well as the read path.
  `cache_architecture_guard::every_cache_backend_wrapper_forwards_state_reconciliation` fails if a
  wrapper stops forwarding it.
- [x] Degraded reads serve only locally confirmed degraded writes; a primary miss discards local
  bytes so a later outage cannot resurrect them.
- [x] Same-key operations are serialized end to end by a per-key lease (`fallback.rs`
  `KeyLockLease`), which restores strict per-key ordering without the 256-stripe collateral
  blocking that made one stalled Redis call stall ~256 unrelated keys. The lock map drops an entry
  as soon as its last holder releases it, so it cannot grow with key cardinality.
- [x] `CacheInvalidationMessage` is the single owner of transport limits;
  `VersionedCacheInvalidation::to_message` validates through `try_new` and returns
  `CacheInvalidationPayloadError::TransportRejected` instead of an `Ok` that publish would drop.
  The duplicate unbounded `CacheInvalidationGapTracker` was deleted;
  `BoundedCacheInvalidationGapTracker` is canonical.
- [x] `publish` / `publish_invalidation` return `Result` (`CacheInvalidationError::{InvalidMessage,
  SharedTransport}`), `publish_durable` propagates `DurableCacheInvalidationError::Transport`, and
  publishing reuses one lazy `ConnectionManager`.
- [x] A shared backend's identity now includes the Redis circuit-breaker policy, so
  `backend_with_options` cannot be served a backend built with another caller's breaker settings;
  the identity doc claim ("every factory option that changes the instance") is finally true.
- [x] Process-local registries are bounded and prune dead entries (`shared_backends` 4096 with
  `strong_count` pruning; backend-generation registry prunes states that only the registry still
  references). Backend construction is single-flighted per key.
- [x] Reserve one bounded registry identity before backend construction and preserve active
  reservations and retained handles through cleanup. Saturation rejects new identities without
  constructing an unmanaged Redis/fallback backend; rejected handles return errors rather than
  reporting successful cache operations. Regression sources cover saturation and retained identity;
  compilation and execution remain pending.
- [x] Degenerate backend configuration (zero TTL / zero capacity) is floored, logged at `error`
  level and counted in `rustok_cache_invalid_backend_configuration_total`; `load_or_fill` rejects a
  zero TTL outright.
- [x] `CacheTtlPolicy::fixed` rejects a zero TTL at construction, like `deterministic_jitter`
  already did. Previously a zero-TTL policy was constructible and then rejected in three separate
  places at use time (load, policy load, refresh), so the invariant had three owners instead of
  one.
- [x] The structured Redis target (`redis_host`/`redis_port`/`redis_db`) is validated as a target:
  an unusable host is rejected by `validate()` and leaves `resolved_url()` empty, instead of falling
  back to the `redis://localhost` composition base and pointing the runtime at a different Redis.
- [x] Removing credentials from a Redis URL has one owner: `redis_url_has_password` decides whether
  a document needs rewriting, `redis_url_without_password` / `redis_url_without_credentials` do the
  removal, and both removals fail closed. The host settings service no longer manipulates URLs
  itself with ignored `set_password`/`set_username` results, which could have returned the password
  while claiming to have redacted it.
- [x] `CacheTtlPolicy` is opaque (`CacheTtlPolicyKind` is private), so the rejecting constructors are
  the only entry point and the invariant cannot be bypassed by building `Fixed(Duration::ZERO)`.
  The use-time checks stay as fail-closed defense for values built inside the crate.
- [x] Redis readiness distinguishes transport from recovery: `connectivity_healthy`,
  `generation_recovery_pending`, `recovery_error`, `is_connectivity_healthy()`, and the
  `rustok_cache_redis_generation_recovery_{pending,failed}` gauges.
- [x] One readiness answer for one process: `CacheHealthReport` now carries
  `redis_recovery_pending`/`redis_recovery_error`, `is_connected()` is the transport view and
  `is_healthy()` the same predicate as `RedisCacheStatus::is_healthy`. Previously the report
  answered connectivity only, so a recovery backlog was healthy at the HTTP readiness probe and
  unhealthy in `CacheModule::health()`; the probe now names the recovery cause instead of claiming
  a transport outage.
- [x] Refresh validates the envelope against a clock read after the loader returns
  (`CacheRefreshClock::{System, Fixed}`) and clamps the stored TTL to the envelope hard expiry.
- [x] `CacheEnvelope::decode` rejects trailing bytes instead of accepting a plausible prefix
  (regression test covers appended junk and a truncated record).
- [x] Deployment Redis-URL precedence has one owner: `rustok_cache::resolve_redis_url`
  (`explicit url` → `RUSTOK_REDIS_URL` → `REDIS_URL`, blank values treated as absent) with a pure,
  testable helper. Before, the rules existed twice — a private copy in the crate's `service.rs` and
  an independent copy in the host's `redis_runtime.rs` — so the two could drift; the host now
  re-exports the crate's function.
- [x] Cache settings have one owner: `CacheSettings` resolves/validates/redacts/merges, the host
  settings service reports the deployment-resolved document and rejects a write that would
  redirect the running process, and a redacted read preserves the password inside `redis_url`.
- [x] A password is scoped to a target, not to a document: `same_redis_target` (scheme, host, port,
  database, username; the password is excluded) gates every restore in both merge paths, a
  read-modify-write that moves to another target is merged with no secret, and `REDACTED_SECRET` is
  never treated as a credential (`has_password` ignores the mask in the URL too, and a mask that
  cannot be replaced by a real secret is stripped instead of stored).
- [x] The cache admin form builder mirrors the document contract: `in-memory` with a Redis target and
  a Redis mode without any target are rejected with a field-level error instead of being submitted
  for the server to refuse, and target fields are trimmed rather than stored with whitespace.
- [x] The cache admin server functions are real adapters: runtime `CacheService` health and a
  host-provided `CacheSettingsAdminPort` for settings, and the form builder returns a validation
  error instead of substituting defaults. The port and admin transports carry the persisted
  `schema_version` in both directions and send `expected_schema_version` on save, so concurrent
  admin edits fail with a conflict instead of last-write-wins.
- [ ] Reconcile the [native Cache operations](../admin/src/transport.rs) and
  GraphQL settings [read](../../../../apps/server/src/graphql/settings/query.rs)
  and [write](../../../../apps/server/src/graphql/settings/mutation.rs) checks.
  Native operations use `rustok_api::authorizes_host_or_permission` with
  tenant scope checks. The generic GraphQL operations require the effective
  tenant settings permission. Keep `cacheHealth` evidence separate and test
  both positive and denied cases before declaring parity.
- [x] One instrumentation wrapper (`src/instrumentation.rs`): the three near-identical copies
  reported different `stats()`. Counting is now defined once — `hits`/`misses` are the calls the
  wrapper observed (no adding inner counters, which double counted every hit), `evictions` are
  inner capacity evictions plus successful invalidations, `entries` is delegated.
- [x] Shared generation loss converges the fleet instead of splitting it: a shared counter below a
  trusted local observation is restored with an atomic "advance only" script
  (`GENERATION_CATCH_UP_SCRIPT`) and served as `SharedRedis`; the catch-up outcome is exported as
  `rustok_cache_generation_shared_catch_up_{writes,failures}_total`, and a divergence that could
  not be healed still degrades to `LocalFallback` with an explicit warning.
- [x] `CacheRefreshSchedule` no longer overloads one variant: `Fresh` (fresh hit) and `Filled`
  (synchronous load) are separate from the scheduled outcomes, so hosts can measure refresh hits.
- [x] `LocalCacheInvalidationSubscription::recv` documents the `Lagged` recovery contract
  (clear/rebuild the owned namespace before resuming fast-path processing).
- [x] A bump whose `INCR` succeeded but whose local snapshot could not be updated returns
  `CacheGenerationError::SharedBumpAppliedLocalLag { generation, detail }` instead of a generic
  error, so callers re-read the generation instead of retrying and rotating twice.

### P1. Load, chaos and tuning evidence

- [ ] Exercise synchronized expiry, oversized payloads, hot-key contention, refresh saturation,
  lease expiry and invalidation listener lag.
- [ ] Exercise generation snapshot capacity, generation read/bump failure and CAS contention or
  timeout behavior.
- [ ] Measure marketplace hot-slug coalescing, channel token rollover, Flex generation full-clear
  cost and SEO cursor catch-up under concurrency.
- [ ] Tune byte budgets, TTLs, jitter, negative TTLs and concurrency limits from observed workload
  distributions and latency objectives.
- [ ] Validate the initial Prometheus thresholds against production baselines and document any
  changes with rollback criteria.

### P2. Atomic local CAS execution evidence

- [x] Local CAS implementation and source guard use Moka key-level entry compute.
- [x] Permanent gate is wired to execute expiry, eviction, exactly-one-winner contention and
  concurrent invalidation/CAS stress coverage.
- [ ] Record a successful execution of the full local CAS suite on the verified revision.

### P3. Remove the empty core compatibility feature

- [ ] Delete the empty `rustok-core/redis-cache` feature and update every script, documentation and
  workflow command atomically. Do not replace it with an alias or another compatibility feature.
  The workflow edit requires explicit CI/CD authorization under `AGENTS.md` rule 7.

### SQL-backed cache decision

Keep Redis and bounded in-memory caching as the supported choices. Revisit a
SQL-backed cache only for a deployment that requires shared cache semantics,
cannot use Redis, and demonstrates that direct owner queries and the local
cache miss an agreed availability or latency target. Before adding a backend,
measure the additional database load and verify TTL, CAS, namespace
invalidation and recovery against the same cache contract.

## Verification

```bash
cargo fmt --all -- --check
cargo check -p rustok-core --lib --features redis-cache
cargo check -p rustok-cache --lib
cargo check -p rustok-cache --all-targets --no-default-features
cargo check -p flex --lib
cargo check -p rustok-auth --lib
cargo check -p rustok-product --lib
cargo check -p rustok-commerce --lib
cargo check -p rustok-forum --lib
cargo check -p rustok-channel --lib
cargo check -p rustok-server --lib
cargo test -p rustok-core cache --lib --features redis-cache
cargo test -p rustok-core --test cache_atomic_backend_guard
cargo test -p rustok-cache --lib
cargo test -p rustok-cache --no-default-features
cargo test -p rustok-cache --test alert_rules_guard
cargo test -p rustok-cache --test atomic_cas
cargo test -p rustok-cache --test invalidation_failure_metrics
cargo test -p flex cache_generation --lib
cargo test -p rustok-channel invalidation_generation --lib
cargo test -p rustok-channel sqlite_triggers_advance_generation_and_replay_preserves_it --lib
cargo test -p rustok-server channel_cache_invalidation --lib
cargo test -p rustok-server --test channel_cache_resolved_value
cargo test -p rustok-server tenant_locale_generation --lib
cargo test -p rustok-server seo_redirect_cache_reconciliation --lib
cargo test -p rustok-server field_definition_cache_generation --lib
cargo test -p rustok-server \
  --test cache_architecture_guard \
  --test cache_legacy_fallback_guard \
  --test tenant_cache_architecture_guard \
  --test marketplace_cache_architecture_guard \
  --test channel_cache_architecture_guard \
  --test locale_cache_architecture_guard \
  --test tenant_locale_generation_guard \
  --test seo_redirect_cache_reconciliation_guard \
  --test field_definition_cache_runtime_guard \
  --test field_definition_cache_generation_guard \
  --test rate_limit_cache_runtime_guard \
  --test cache_redis_monitor_architecture_guard \
  --test cache_worker_guardrail_architecture_guard
RUSTOK_CHANNEL_TEST_POSTGRES_URL=postgres://postgres:postgres@127.0.0.1:5432/rustok_channel \
  cargo test -p rustok-channel --test postgres_invalidation_generation -- --ignored --nocapture --test-threads=1
RUSTOK_FLEX_TEST_POSTGRES_URL=postgres://postgres:postgres@127.0.0.1:5432/rustok_channel \
  cargo test -p flex --test postgres_cache_generation -- --ignored --nocapture --test-threads=1
cargo clippy -p rustok-core --lib --features redis-cache -- -D warnings
cargo clippy -p rustok-cache --lib -- -D warnings
cargo clippy -p rustok-cache --all-targets --no-default-features -- -D warnings
cargo clippy -p flex --lib -- -D warnings
cargo clippy -p rustok-channel --lib -- -D warnings
cargo clippy -p rustok-server --lib -- -D warnings
cargo xtask module validate cache
cargo xtask module test cache
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379/ \
  cargo test -p rustok-cache -- --ignored --nocapture --test-threads=1
RUSTOK_CACHE_REDIS_SERVER_BIN=/usr/bin/redis-server \
  cargo test -p rustok-cache backend_created_during_startup_outage_recovers_shared_generation \
  --lib -- --ignored --nocapture --test-threads=1
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379/ \
  cargo test -p rustok-cache --test atomic_cas -- --ignored --nocapture --test-threads=1
RUSTOK_CACHE_REDIS_SERVER_BIN=/usr/bin/redis-server \
  cargo test -p rustok-cache --test fallback_cas_live -- --ignored --nocapture --test-threads=1
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379/ \
RUSTOK_CACHE_REDIS_SERVER_BIN=/usr/bin/redis-server \
  cargo test -p rustok-server tenant_locale_generation --lib \
  -- --ignored --nocapture --test-threads=1
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379/ \
  cargo test -p rustok-server redis_publication_drives_remote_replica_readiness_recovery \
  --lib -- --ignored --nocapture --test-threads=1
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379/ \
RUSTOK_CACHE_REDIS_SERVER_BIN=/usr/bin/redis-server \
  cargo test -p rustok-server --test channel_cache_resolved_value \
  -- --ignored --nocapture --test-threads=1
```

## Administrative backend switching (proposed, not implemented)

The current deployment-selected runtime remains immutable. Do not replace the
registered `CacheService` or re-run application bootstrap to change cache mode.
Existing backend handles, invalidation subscriptions, Redis coordination and
worker readiness would continue to refer to the old runtime.

Before implementation, record the changed ownership and cutover semantics in
an ADR extending the Platform and module settings and Single-generation
runtime bootstrap decisions. The proposed boundary is:

- One stable, clone-shared Cache-owned runtime handle; backend handles retained
  by consumers resolve the admitted backend generation on each operation.
  Keep local invalidation channel identity independent of the selected backend.
- A globally authorized, revision-checked operational command owns desired
  mode and activation state, not a tenant settings write. Keep credentials
  deployment-owned; never persist or expose them through activation receipts.
  Define fleet scope and durable admission before exposing a cluster-wide switch.
- Prepare and verify the candidate without serving it. Fence new cache fills,
  drain or reject stale in-flight work (including CAS and coalesced loads),
  recover generation authority and establish required subscriptions before
  publishing the new generation. Cache misses must remain safe during cutover;
  generation regression or incomplete recovery must not admit cached values.
- Supervise the Redis monitor and subscription workers across both directions
  of the transition, with explicit readiness and bounded retirement of the old
  generation. Stop/shutdown must prevent further activation.
- Keep distributed coordination (rate-limit counters, leases and other
  authority-bearing primitives) separate from evictable cache data. A cache
  mode change must not reset quotas, silently fall back to local admission,
  or redirect a live coordination authority.
- Preserve the current administrative rejection of incompatible settings
  until an end-to-end activation contract exists. Do not report persisted
  intent as effective runtime state.

The first source cleanup removes the alternate rate-limit constructor accepting
a raw Redis client; production and regression fixtures use the CacheService
factory. The rate-limit architecture guard now reflects the existing
non-evicting fixed-window implementation, rather than requiring Moka idle
expiry. Compilation and live verification remain outstanding.

Source step: namespace writes and CAS no longer replay across a generation
rotation. The coalesced loader captures its epoch before invoking the source,
and background refresh retains the observed epoch through CAS. Regression
sources cover an in-flight write, a loader completing after rotation and
identical bytes in a newer namespace. This is local observed-generation
protection; owner-specific direct read/load/write sequences and distributed
cutover admission still require review. Compilation and tests are unrun.

Source step: deployment-selected entry-count and weighted factories share one
construction path for admission, Redis/fallback selection, namespace fencing,
recovery and instrumentation. Capacity policy remains distinct in the registry.
The Rust and script architecture guards follow that owner boundary. Explicit
memory-only factories and distributed coordination retain their contracts.
Runtime mode selection is still immutable; activation and retirement of backend
generations have not been implemented. Compilation and regression execution
remain pending.

Source step: the registry now publishes stable managed value-backend handles
with a shared terminal admission fence. Runtime shutdown closes admission after
worker/event drains have been attempted; initialization after shutdown cannot
publish a value backend. Retirement releases concrete targets and rejects late
construction and source fills, without changing the invalidation bus or
coordination authority. This is terminal retirement only: replacement-target
activation, an in-flight I/O drain barrier for live cutover, and coordinated
subscription changes remain open. Regression sources are unrun.

Source step: managed value-backend I/O and construction share cancellation-safe
read leases, with terminal retirement followed by a bounded exclusive drain in
server shutdown. Managed write epochs now include a unique process-local target
activation identity; stale tokens cannot cross target recreation even when the
namespace generation is equal. Regression sources exercise blocked reads,
cancelled operations, late construction and cross-activation CAS. Source loaders
are fenced, not awaited by the I/O drain. The live cutover protocol, candidate
validation and coordinated subscription activation remain unimplemented.
Compilation and regression execution are pending.

Source step: serving clones now share one resolved deployment target and client.
Candidate preparation uses the same target constructor and the production
primary without fallback or generation registration. Explicit target validation,
a single-flight admission limit, bounded binary CRUD/CAS probes, secret-free
returned errors and shutdown fencing are implemented. Regression sources cover
serving-state isolation, malformed or missing targets, concurrent preparation,
retired admission and Redis unavailability (including feature-disabled builds).
Redis candidate validation now covers the deduplicated registered physical
value-prefix inventory at preparation time (generic probe only if empty).
It exercises disposable TTL-bounded keys in the observed namespace and,
for unique generation states, the candidate counter's namespace. Canonical
generation keys are read without repairing or publishing observations;
regression below a trusted local floor, malformed or exhausted counters
reject preparation. Missing counters are reported distinctly from zero.
Aliased states explicitly require domain-owner evidence; no guessed counter
is read. The report is point-in-time only: future namespaces, real-key ACL
patterns, generation writes, distributed coordination, and subscriber
readiness still require separate cutover evidence.
Candidate transport validation now shares the production Redis subscribe and
publish wire operations. It checks SUBSCRIBE on the host-declared channel
inventory (deduplicated, bounded, including memory deployments), then
round-trips an exact nonce on a dedicated random probe channel. It drops
temporary subscriptions without spawning workers or publishing application
events, changing local bus metrics, or acknowledging recovery. This is
transport evidence only: exact application PUBLISH ACLs, durable generation
recovery, handoff readiness and fleet admission remain open.
The four server durable subscribers now use a fallible subscribe/recover
contract. Failed post-subscribe recovery exits before buffered delivery,
leaving the existing supervisors to reconnect and recover. Tenant and
tenant-locale Redis recovery use a verified shared generation read, rejecting
local fallback even if the local value matches the checkpoint. The existing
owner recovery and local bus remain unchanged. This is a prerequisite for
handoff, not a new transport activation or fleet readiness receipt.
The value factory, namespace generation store and invalidation transport
now share the same resolved target allocation rather than separate copies
of its Redis policy and client. No mutable target slot or additional
coordinator is introduced. Existing distributed counters and acquired
leases are intentionally not migrated by value-cache activation. The
shared target remains immutable until the full authority and subscriber
handoff can be published safely.
Shared generation catch-up compares canonical signed-64-bit decimal strings
atomically, avoiding Lua rounding. A failed local observation after repair
is not reported as verified shared authority. Serving and candidate GET
validation share one parser; the candidate still rejects exhausted counters.
Live activation and fleet cutover remain open.
The reversible local admission barrier now shares the terminal I/O lock:
a single owner drains admitted futures within a bounded acquisition deadline;
cancellation, timeout or dropping the guard reopens admission unless shutdown
has retired the service. Retained handles survive rollback, and new construction
waits rather than returning a permanently rejected handle. Memory-to-memory
replacement now publishes a fresh target for every registered handle under
this barrier after all replacements pass health validation. It
uses the existing factory, retains the service and local bus, and rejects
foreign/stale candidates and retirement. Invalidations wait for rollback or
publication; terminal retirement wakes queued calls. No Redis target change,
generation recovery or subscriber handoff occurs yet. Regression sources cover
timeout, cancellation, rollback, waiting construction, invalidation, foreign
and stale candidates, failed preparation and terminal precedence.
Compilation and tests are unrun.

Required cutover evidence includes memory-to-Redis and Redis-to-memory with
retained clones, in-flight load/CAS, subscriber gap recovery, candidate
failure, concurrent activation, cancellation/shutdown, and multi-replica
admission. No hot-switch capability is claimed by this plan.

## Completion gates

- Source-complete work becomes **compiled verified** only after the targeted commands pass on the same
  revision.
- Redis behavior becomes **live verified** only after isolated Redis evidence passes on that revision.
- Do not claim cache hardening complete while any P0 item remains open.

## Change rules

1. Keep reusable backend wiring, invalidation primitives and fallback policy in `rustok-cache`.
2. Keep domain cache identity and recovery policy in the owning module.
3. Update the crate README, inventory, operations runbook and module plan with contract changes.
4. Update the central implementation-plan registry only for status and nearest priority.
5. Prefer a correctness-preserving miss over serving unversioned stale data.

## Periodic release verification handoff

- Cycle: `cycle-001`
- Status: `blocked`
- Last verified at (UTC): `2026-10-27`
- Scope inspected: `cache ownership and documentation; Redis and in-memory backend contracts; degraded fallback and pending invalidation behavior; atomic CAS; durable invalidation and generation recovery; settings/target resolution and secret handling; TTL, refresh, lease and envelope policy; permanent workflow coverage`
- Findings: `P0=0, P1=0 at source level, P2=0, P3=2`
- Fixed in this pass: `the P2. Logical-consistency pass (2026-10-27) list above: fail-closed fallback and recovery reconciliation, single invalidated-transport owner with a bounded gap tracker, one credential-removal policy for Redis URLs, structured-target validation, opaque zero-TTL policy, single instrumentation wrapper, generation catch-up after a lost shared counter, recovery-aware readiness in every consumer, and the shell-script, host and settings-service parity items`
- Remaining risks or blockers: `no compiled or live evidence exists on this revision: the review environment has no Rust toolchain and no Redis, so every command in the Verification block below is still outstanding; the empty rustok-core redis-cache compatibility feature remains P3 removal debt and its workflow edit needs explicit CI/CD authorization (AGENTS.md rule 7); the P1 load/chaos/tuning evidence items and every P0 evidence item remain open until those runs happen`
- Evidence: `a tree-sitter Rust parse of all 6149 tracked .rs files reports no syntax errors (the single reported failure, apps/server/src/graphql/schema.rs, is the parser's missing support for attributes on struct-literal fields and is pre-existing); each fix above carries a regression test or an architecture guard, but none of them were executed`
- Next action: `run the Verification block on this revision, then the live Redis evidence, then close the remaining P0/P1 items and update this handoff with the actual job results`
- Resume command: `cargo fmt --all -- --check && cargo check -p rustok-cache --lib && cargo test -p rustok-cache --lib && cargo clippy -p rustok-cache --lib -- -D warnings && cargo xtask module validate cache && cargo xtask module test cache`

### Host counter boundary — 2026-12-23
Both memory and distributed fixed-window admission counters now live behind CacheService and FixedWindowCounter. The server preserves identity, quota and HTTP policy, but no longer holds a backend-specific counter implementation, Moka dependency or production Redis SDK dependency. Redis client access is owner-private. Cache values and coordination are distinct: no quota fallback or eviction is introduced. The independent owner-admission CI job covers memory-only builds, real Redis sharing across services and existing HTTP fail-closed policy.

### Tenant-local fences and settings document ownership — 2026-12-23

The bounded local tenant version fence is now a Cache-owned primitive
shared by the host's channel and locale L1 caches. Its overflow and
full-registry invalidation behavior remains fail-closed; test injection is
available only with the explicit test-support feature. It is not the
durable shared namespace generation.

Deployment policy, admin document validation, secret redaction and
credential-free immutable target mirroring are implemented inside Cache.
The host persists only the owner-prepared document and retains its
transaction/CAS and authorization. Mirroring rejects a changed ACL username,
target URL or query options; neither a missing target nor a different
target may inherit a stored secret. Operator settings Debug does not
expose raw credentials, including malformed URLs.
