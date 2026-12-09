# Crate API: rustok-events-module

## Public surface

### Primary Public Types
- `EventsModule`: Core runtime module implementing `RusToKModule` for event capabilities.

### Public modules
- `module`: Module definition and RusToKModule lifecycle trait implementation.

### Optional publisher composition

Select `outbox-publisher` or `iggy-publisher` to compile the corresponding
database backend. Neither is needed to register `EventsModule`. With either
feature, the crate exposes `runtime_publisher` for CLI calls,
`database_publisher` for independent processes, `database_transport` for
registry-only composition, and `DatabaseEventWriter` for owner transactions
without an injected publisher. The transaction writer resolves delivery on the
existing transaction connection.

With both features, the admitted journal takes precedence and an incomplete
Iggy binding fails closed. An Iggy-only build requires an admitted journal
and never selects Outbox. An Outbox-only build refuses a PostgreSQL database
with an initialized, unretired Iggy checkpoint, even before broker admission.

With `outbox-publisher`, `OutboxQueueObserver::for_transport` exposes the durable queue read side only
for an admitted Outbox publisher. This also covers a previously saved
Outbox-to-Iggy route during a controlled drain. The standalone Iggy journal
and in-memory transports do not expose this observer. A scrape reads the
full snapshot, the admin status reads only pending and failed counts, and
readiness reads only the oldest pending timestamp. The tenant operator view
uses `tenant_counters(tenant_id)`; the server exposes it to the native admin
through the read-only `rustok-api` diagnostics port after tenant authorization.

## Platform Capability Bindings
- Runtime module adapter for platform events capability.
- Core lifecycle integration with `rustok-core::module::RusToKModule`.

## Domain Collaborations
- Registers the required Events delivery capability and resolves the admitted publisher.
- Delegates concrete profile assembly and lifecycle to the host.
- Exposes alternative delivery backends through one Events boundary; business
  owners never select a transport. Future brokers require contract-compatible
  implementation and admission before becoming selectable.

## Minimum Contract Set

### Input DTOs/Commands
- `EventsModule`: Module descriptor for host module registry registration.

### Domain Invariants
- Module kind is `ModuleKind::Core`.
- The module manifest has no transport dependency. The host assembles the selected transport.
- Health status defers concrete readiness checks to server event runtime.

### Events / Outbox Side Effects
- Provides operator configuration for transactional event delivery.

### Errors / Failure Codes
- Lifecycle errors propagated via `rustok_core::Result`.

