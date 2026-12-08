# Crate API: rustok-events-module

## Public surface

### Primary Public Types
- `EventsModule`: Core runtime module implementing `RusToKModule` for event capabilities.

### Public modules
- `module`: Module definition and RusToKModule lifecycle trait implementation.

### Optional publisher composition

The `database-publisher` feature provides `runtime_publisher` for CLI calls,
`database_publisher` for independent processes, `database_transport` for
registry-only composition, and `DatabaseEventWriter` for owner transactions
without an injected publisher. The transaction writer resolves the journal on
the transaction connection. The database-backed entry points use the admitted
journal when bound and surface incomplete admission.

`OutboxQueueObserver::for_transport` exposes the durable queue read side only
for an admitted Outbox publisher. This also covers a previously saved
Outbox-to-Iggy route during a controlled drain. The standalone Iggy journal
and in-memory transports do not expose this observer. A scrape reads the
full snapshot, the admin status reads only pending and failed counts, and
readiness reads only the oldest pending timestamp.

## Platform Capability Bindings
- Runtime module adapter for platform events capability.
- Core lifecycle integration with `rustok-core::module::RusToKModule`.

## Domain Collaborations
- Registers the Events capability and delegates profile assembly to the host.
- Binds with platform event brokers and event dispatchers.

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

