# Events runtime module contract

## Purpose

This package adapts the Events capability to the RusToK module runtime without
creating a dependency cycle between `rustok-core` and `rustok-events`.

## Responsibility Zone

The adapter owns the `events` module identity, manifest metadata, core-module
registration, dependency declaration, profile selection, transactional publisher
resolution, module-owned admin package placement, and the opaque Iggy consumer
runtime capability exposed through `EventRuntime`. It does not own event
schemas, Outbox persistence, the connector implementation, or host readiness.
The optional `outbox-publisher` and `iggy-publisher` Cargo features compile
each backend separately. Either feature provides the resolver for CLI and
independent writers; the server composes the configured connector and worker
tasks. Events is the single required delivery capability, with Outbox and Iggy
as alternative backends. For specialized contract consumers, Events owns the
persistent cursor, receive, exact ACK, physical poison send and cursor close;
the host keeps only the opaque `ContractConsumer` worker handle and does not
publish raw `Arc<IggyTransport>` through `ServerRuntimeContext`.
Domain modules do not select a backend. The `outbox-publisher` feature exposes
`OutboxIntakeSource`, implementing the shared `SqlEventIntakeSource` port.
Notifications supplies its terminal-ID exclusions and owns settlement; Events
owns SQL source selection, row locking, consumer registration and ACK delegation.
Under `outbox-worker`, Events also owns `LocalEventDeliveryTransport`, which
awaits the existing Core listener registry for both root wire representations
and sealed families. The host supplies the listener bus before binding the
registry; the target fails closed until the registry is active. Relay startup
verification and metrics are exposed by `RelayRuntimeConfig`. Events also owns the optional physical DLQ
observer, enabled only for the historical `outbox_iggy` route; standalone
Iggy is intentionally inactive and Outbox is not applicable. The host supplies
the admitted connector lazily to this observer, registers its lifecycle handle
and joins it on shutdown. Specialized consumer connector shutdown is performed
through `EventRuntime` after consumer workers drain. Specialized cursor
admission checks stop before route lookup and again after final generation
verification. If admission is refused, Events closes the unpublished cursor;
a cleanup failure is reported as a close failure, retaining the route error
when both fail. The profile declares whether a SQL relay is required; the
host uses this requirement for startup and readiness, rejecting missing or
unexpected relay configuration. Focused regressions are authored but unrun.
WAL publisher and host module-topic recovery share the same stop-aware
reopen admission. An opening operation settles before stop is rechecked;
a late replacement is closed and cannot restore readiness. Unrecovered
publisher failures and cursor close failures survive shutdown, including
failure to close a late replacement. Focused recovery regressions are
authored but unrun. Full single-backend
host/installer composition remains open. Future brokers must integrate behind Events;
RabbitMQ is not currently implemented.

## Integration

`EventsModule` registers as a required core module independently of the host's
delivery profile. Canonical typed contracts are imported from
`rustok-events` by their publishers and consumers. The server composes delivery
runtime state before injecting the publisher into its modules and workers.
CLI commands reuse an injected publisher when available. An independent process
sharing the writer database resolves the admitted journal or Outbox through this
module. An initialized journal awaiting broker admission blocks publication
during cutover.

## Admin delivery settings

Events owns the global delivery profile selector in both admin clients. The
selector offers **Outbox** and **Iggy**. Selecting Iggy embeds the connector's
settings panel for a bundled or external connection. Saving Iggy requires
connector readiness and an initialized PostgreSQL journal. Deployment settings
and the save endpoint accept only those two profiles. A previously saved
`outbox_iggy` value remains readable while operators drain the old route. The
[event flow contract](../../../../docs/architecture/event-flow-contract.md)
records the delivery routes and cutover status.

## Known Limitations / Pending Implementation

The released Iggy successor settlement coordinator now selects its destination
through an internal, closed retirement-target contract. The only implemented
destination is Outbox; it supplies relay-policy admission and local resume
checks. The coordinator retains source/owner/neutral settlement and persists
the admitted profile atomically with journal retirement. The explicit
Outbox operator command and its evidence format remain unchanged.

This is a source-level separation of the retirement destination, not a
universal transport lifecycle or runtime-certified cutover. Subscription
restoration and delivery continuation for other destinations require their
own implemented contracts. Independent Module Build consumption still uses
Iggy; Outbox retirement does not migrate it. The combined host feature and
full live multi-owner transition verification remain open.

## Verification

- The [server delivery fixture](../../../../apps/server/tests/event_bus_runtime_guard.rs)
  exercises both `database_publisher` and `DatabaseEventWriter`. It covers
  rollback and delivery on SQLite and PostgreSQL Outbox with Iggy stopped,
  rejection while an initialized journal awaits broker admission, and WAL
  delivery without `sys_events` in both connector modes.
- `cargo check -p rustok-events-module`
- `cargo test -p rustok-events-module`
- `cargo xtask module validate events`
- `cargo xtask validate-manifest`

## Related Documentation

- [Adapter implementation plan](implementation-plan.md)
- [Canonical Events documentation](../../../libs/rustok-events/docs/README.md)
- [Canonical Events implementation plan](../../../libs/rustok-events/docs/implementation-plan.md)
- [Platform event flow](../../../../docs/architecture/event-flow-contract.md)
