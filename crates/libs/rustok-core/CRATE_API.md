# rustok-core / CRATE_API

## Role

`rustok-core` is the platform foundation runtime crate for RusToK.
It owns the minimal platform-wide runtime contracts, kernel types, and foundational primitives
consumed across the host server (`apps/server`) and all sovereign domain modules (`crates/modules/*`).

`rustok-core` contains **no domain-specific business logic** (e.g., cart operations, checkout flows, catalog structures)
and no transport-level port declarations (which are owned by `rustok-api`).

## Public surface

The `server` feature exposes [bound_write::BoundWrite and WriteError](docs/README.md#bound-writes)
for transactional edits of a locked aggregate through the selected event writer.

### 1. Module Lifecycle & Registry

- `RusToKModule` — base trait defining module metadata, lifecycle hooks, migration sources, and event subscribers.
- `ModuleRegistry` — container managing module registration, topological sorting, and lifecycle orchestration.
- `ModuleContext`, `ModuleEventListenerRegistry`, `ModuleKind` — execution context and event listener registration.
- `ModuleMigration`, `MigrationSafetyMetadata` — phased database migration descriptors and invariants.

The migration foundation owns the exact restored PostgreSQL identity,
catalog observation, canonical migration lock key and ordered journal hash.
`observe_restored_database` reads those facts under the transaction migration
fence in a caller-provided read-only snapshot; owner diagnostics use
`RestoredOwnerReferenceObservation` and `LocalStorageVerification` solely as
cross-owner recovery evidence. None of these facts grants serving authority.

The migration foundation also exports `MigrationSafetyAssessment`:
`AdditiveSafe`, `MaintenanceRequired { reasons, locks_table, is_destructive }`,
and `Unknown { reasons }`. `is_additive_safe()` examines the variant;
`denial_reasons()` supplies a nonempty diagnostic for every rejected assessment,
including absent or whitespace-only explanations. No unknown/missing serialized
variant defaults to safe. The producer retains plan identity and evidence scope;
the modules owner retains update authorization. See the
[shared assessment decision](../../../DECISIONS/2026-11-05-migration-safety-assessment.md).

### 2. Runtime Context & Caching

- `AppContext` — platform execution context providing access to database, cache, and search backends.
- `CacheBackend` — async cache trait supporting atomic compare-and-set (`CacheCompareAndSetOutcome`), TTL, and invalidation.
- `InMemoryCacheBackend` — lock-free/atomic in-memory cache backend implementation.
- `CacheStats` — operational hit/miss and key eviction counters.
- `SearchBackend` — neutral search abstraction trait.

### 3. In-Process Events & Backpressure

- `EventBus` — decoupled publish/subscribe bus for asynchronous domain events.
- `EventDispatcher` — reliable event dispatch loop supporting retry semantics and backpressure.
- `MemoryTransport` — bounded, reliable in-memory transport implementation.
- `BackpressureController`, `BackpressureConfig`, `BackpressureMetrics` — adaptive flow control and concurrency throttling.
- `DomainEvent`, `EventEnvelope`, `EventSchema` — generic event payload envelopes.

### 4. Canonical Money Arithmetic (`money`)

The public native namespace reexports the same implementation from the storage-free [rustok-money kernel leaf](../rustok-money/README.md); portable contracts depend on the leaf directly.

- ISO 4217 minor-unit exponent resolution (`currency_exponent`).
- Currency-aware exact rounding (`round_to_currency`, `round_to_fixed`).
- Major-unit and minor-unit conversions (`to_minor_units`, `from_minor_units`, `to_fixed_point_units`, `from_fixed_point_units`).
- `MoneyError` — typed arithmetic failure modes preventing silent truncation or zero-value bugs.

### 5. Resilience & Asynchronous Utilities

- `CircuitBreaker`, `CircuitBreakerConfig`, `CircuitBreakerError`, `CircuitState` — stateful failure isolation.
- `RetryPolicy`, `RetryStrategy` — exponential and constant backoff policies.
- `retry`, `timeout`, `batch`, `parallel` — asynchronous functional flow combinators.
- `Throttler`, `Debouncer`, `Coalescer` — request rate regulation and duplicate suppression.

### 6. Identity, RBAC & Security Context

- `generate_id`, `parse_id` — ULID/UUID platform identity generators.
- `Rbac`, `SecurityContext`, `PermissionScope`, `SecurityActorKind` — runtime authorization evaluation context.
- `rbac::{Permission, has_effective_permission}` — the shared permission vocabulary and effective-grant check for runtime callers, re-exported from the canonical platform contract.
- `i18n::MAX_LOCALE_TAG_LEN` — the canonical persisted locale size bound for runtime keys.
- `security_context_from_access_token` — token claim extraction to security context.
- `RateLimiter`, `InputValidator`, `SecurityHeaders` — defensive HTTP and payload validation primitives.

### 7. Flex & Custom Fields Schema (`field_schema`)

- `CustomFieldsSchema`, `FieldDefinition`, `FieldType`, `ValidationRule` — extensible JSON schema validation engine.
- `HasCustomFields` — trait for entities supporting user-defined custom attributes.
- JSON utility helpers (`json_field_extract`, `json_field_eq`, `json_object_depth`).

### 8. Typed Errors (`typed_error` & `error`)

- `DomainError`, `ErrorCode`, `ErrorCategory`, `TypedResult` — structured machine-readable error responses.
- `Error`, `RichError`, `ValidationErrorBuilder` — flexible operational error types.

### 9. Prelude (`rustok_core::prelude`)

The prelude exports foundational types (`AppContext`, `CacheBackend`, `InMemoryCacheBackend`,
`EventBus`, `generate_id`, `DomainError`, `ErrorCode`, `TypedResult`, `CircuitBreaker`,
`SecurityContext`, `Rbac`, `UserRole`, `UserStatus`) commonly needed across domain crates.

## Feature flags

- `default` — Core runtime contracts, in-memory caching, events, resilience, money, and error types.
- `server` — Enables `rustok-api/server` feature propagation for host integration.
- `redis-cache` — Empty compatibility feature for workspace build configurations.

## Primary entry points

- [`RusToKModule`](src/module.rs): Base trait for sovereign native domain modules.
- [`ModuleRegistry`](src/registry.rs): Central registration and lifecycle dispatch engine.
- [`AppContext`](src/context.rs): Runtime container for database connection and platform services.
- [`InMemoryCacheBackend`](src/cache_atomic.rs): Thread-safe in-memory cache backend with atomic CAS semantics.
- [`EventBus`](src/events/mod.rs): Platform in-process asynchronous event bus.
- [`money::round_to_currency`](../rustok-money/src/lib.rs): Canonical ISO 4217 rounding and exponent resolution.

## Invariants

1. **Zero domain business logic**: `rustok-core` contains no domain models, checkout logic, or user credential schemas.
2. **Safe currency calculations**: Money conversions never use floating-point types; exponents are governed by ISO 4217.
3. **Atomic cache consistency**: All cache backends provide deterministic compare-and-set semantics for concurrency safety.
4. **Structured error propagation**: Errors must not be swallowed; all failures produce typed domain or operational results.

## Minimum Contract Set

### Input DTOs/Commands

- `ModuleContext` carries database connection handles and configuration access during module initialization.
- `EventBus::publish` accepts `EventEnvelope<DomainEvent>` or generic typed event envelopes.
- `CacheBackend::compare_and_set` accepts key, expected version/value token, new payload, and TTL.
- `money::round_to_currency` accepts `Decimal` amount and ISO 4217 currency code.
- `RateLimiter::check_rate_limit` accepts client key, configured rate limits, and returns `RateLimitResult`.

### Domain Invariants

- `AppContext` preserves isolation across tenant scopes; cache keys must be namespace-qualified.
- Currency math strictly validates currency codes against known ISO 4217 exponents (rejecting invalid exponents).
- Compare-and-set operations guarantee race-free atomic updates; on mismatch, return `CacheCompareAndSetOutcome::Mismatch`.
- Circuit breakers transition across `Closed`, `Open`, and `HalfOpen` states deterministically without panicking.

### Events / Outbox Side Effects

- `EventBus` delivers in-process events to registered handlers with configurable backpressure and timeout semantics.
  Its no-subscriber debug event reports only the canonical event type, not
  domain payloads. The return error and dropped-event counters are unchanged.
- `BackpressureController` monitors event queue depth, dropping or queueing per configured `ReliabilityLevel`.
- Caching side-effects must remain decoupled from durable database state transitions.

### Errors / Failure Codes

- `DomainError` uses strongly-typed `ErrorCode` with mapped HTTP status codes.
- `MoneyError` distinguishes invalid currency codes, overflow, and unsupported exponent ranges.
- `CircuitBreakerError::Open` explicitly signals downstream service unavailability to avoid cascading failure.
- `ConfigError` and `FieldError` provide granular validation failure reasons.

## Transactional event transport

`rustok_core::events::TransactionalEventBus` is the transport-independent
publisher for owner transactions. The host injects the selected
`EventTransport`. Domain owners use the bus and the event schemas from
`rustok-events` to publish through either delivery profile.

For a fresh sealed fact that must commit with an owner mutation, use
`TransactionalEventBus::append_contract_in_tx`. A missing or
non-transactional transport refuses the append even when the testing
fallback is enabled. The writer does not commit or roll back the owner
transaction. Root envelopes use `TransactionalEventWriter::write_event`.

`TransactionalEventBus::new_strict(transport)` also refuses nontransactional
writes through all `publish*_in_tx` methods (root, typed and caused) even
when the compiled graph enables `test-transport-fallback`. The per-instance
restriction survives cloning and does not disable explicit outside-
transaction publication or real transactional transports. The feature-gated
`new_with_test_fallback(transport)` explicitly selects non-durable compatibility;
a record can survive rollback. The historical `new` constructor still
retains feature-dependent compatibility until its direct callers migrate;
do not use it for strict mixed-graph proofs. The public test utility now
uses explicit constructor selection.

`EventTransport::write_contract_once_in_transaction` accepts a canonical
contract envelope in the caller's transaction. It returns the same UUID for
an exact replay, `ContractEventWriteOnceError::Conflict` for a different fact
under the same identity, and `Unavailable` when the transport cannot prove
the write. Transport decorators forward the capability to their primary.

`AcknowledgedModuleDelivery` is the shared local target for durable
adapters. It requires a running `EventBus` listener registry and awaits
the required root or sealed-family handlers before returning success.

## Acknowledged sealed module delivery (2026-11-01; source only)

- `EventHandler::handles_contract(&ContractEventPayload) -> bool` defaults to false;
  `handle_contract(&ContractEventEnvelope)` defaults to a typed refusal, never fake success.
- `EventDispatcher::start_with_contract_delivery(self) -> Result<RunningDispatcher>` binds
  explicit module handlers to the existing bus. Legacy `start()` remains available for
  best-effort broadcast dispatch.
- `EventBus::has_contract_handler(&ContractEventEnvelope) -> Result<bool>` requires a live
  registry; it does not infer readiness from root broadcast subscriber counts.
- `EventBus::publish_contract_envelope` and `MemoryTransport::publish_contract` validate sealed
  frames and await all matching handlers. `EventBus::publish_root_envelope_and_wait` validates a
  root envelope and awaits every matching root handler through the same live registry; an
  initialized empty registry accepts an unmatched root event. Capacity is bounded with immediate
  refusal, not an extra in-memory queue. Closed/unbound registry and handler errors propagate.
  Acknowledged predicates and handler callbacks (including root error hooks) convert unwinds
  to external delivery refusals without exposing panic payloads in returned errors. Panics are
  not retried inline; Outbox retains the original identity. Concurrent root peers still join
  before refusal. Sealed preflight evaluates all predicates before broker publication.
- The fallible typed startup rejects concurrency/queue settings above Tokio's `MAX_PERMITS`
  before binding or spawning; invalid bounds cannot panic while poisoning the listener registry.

The bus stores a Weak listener binding; the running task owns the strong registration. Stop,
abort, task exit/unwind close it, including a final closure check after awaited handler work.
Cooperative dispatcher join also waits for admitted acknowledged root and sealed delivery,
including root child cancellation cleanup. A closed registry cannot be rebound while those
delivery guards remain held. The caller still owns direct delivery; forced dispatcher abort
does not guarantee cancellation of independent publishers. Regression sources unrun.
This avoids a handler-to-bus ownership cycle. The generic `EventBus.publish_envelope` broadcast
API remains best-effort; only the Outbox relay's root path uses the acknowledged registry method.
Admitted broadcast envelopes hold one RAII backpressure slot shared with concurrent handlers;
pre-poll cancellation and unwind release it, without releasing a preempting primary owner's slot.
Ownership claim, preemption, drop and owner-checked depth decrement share a short synchronous
fence; claim identity uses a distinct Arc token rather than a packed wrapping counter.
A batch release is one saturating atomic depth update, while concurrent publishers retain
atomic admission. This fences stale release operations, not historical per-envelope ownership
transfer across subscriptions; the broadcast API remains best-effort.
The server outbound bus uses `EventBus::with_required_primary` and `subscribe_primary`:
a primary subscription opens send admission atomically, raw observers cannot admit sends,
and closing admission fences subsequent sends before the unread tail is released.
Replacement requires the old ownership token (including in-flight slots) to be dropped.
This avoids historical reservation transfer on the outbound bridge; it does not replay
discarded envelopes. Generic broadcast buses retain their existing contract.
The dispatcher retains child panic evidence and rethrows the original unwind after draining peers
and direct deliveries. Exhausted root-handler retries are counted once at the common retry boundary;
ordinary broadcast handler errors remain best-effort, not durable acknowledgement failures.
The Outbox root path dispatches through the module registry, not arbitrary broadcast
subscribers; this is not a remote broker cursor acknowledgement. Core owns no Inventory switch or domain publisher. Outbox
owns durable retry/DLQ; remote transport consumers still own persistent receive/cursor ACK. The
new delivery definitions are uncompiled/unrun; real runtime evidence remains open. See the
[sealed-family decision](../../../DECISIONS/2026-07-17-sealed-typed-event-families.md#acknowledged-local-contract-listeners-2026-11-01)
and [root-delivery decision](../../../DECISIONS/2026-11-18-acknowledged-root-event-delivery.md).

## Required-module delivery continuation (2026-11-02)

Canonical payloads expose compiled `requires_module_delivery()` policy. Inventory source and
reservation facts cannot be acknowledged by unmatched broker-only fan-out. Core's existing
bounded registry already refuses absent/inactive/unhandled/failing listeners and awaits every
match; it accepts the additive family without domain SQL or a second queue. Host fan-out applies
the policy before primary acceptance. No source success/no-op listener or generic Index
readiness is introduced. Remote cursor ACK and selected current-authority source/replay/Index
handling remain separate unfinished boundaries.
