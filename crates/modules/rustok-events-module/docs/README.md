# Events runtime module contract

## Purpose

This package adapts the Events capability to the RusToK module runtime without
creating a dependency cycle between `rustok-core` and `rustok-events`.

## Responsibility Zone

The adapter owns the `events` module identity, manifest metadata, core-module
registration, dependency declaration, and module-owned admin package
placement. It does not own event schemas, outbox persistence, Iggy transport,
or host runtime readiness.

## Integration

`EventsModule` registers as a required core module independently of the host's
delivery profile. Canonical typed contracts are imported from
`rustok-events` by their publishers and consumers. The server composes delivery
runtime state separately because this adapter has no host runtime context.

## Admin delivery settings

Events owns the global delivery profile selector in both admin clients. The
selector offers **Outbox** and **Iggy**. Selecting Iggy embeds the connector's
settings panel for a bundled or external connection. Saving Iggy requires
connector readiness and an initialized PostgreSQL journal. The save endpoint accepts
those two profiles. The transitional `outbox_iggy` value remains readable for
installations draining the old route. The
[event flow contract](../../../../docs/architecture/event-flow-contract.md)
records the delivery routes and cutover status.

## Verification

- `cargo check -p rustok-events-module`
- `cargo test -p rustok-events-module`
- `cargo xtask module validate events`
- `cargo xtask validate-manifest`

## Related Documentation

- [Adapter implementation plan](implementation-plan.md)
- [Canonical Events documentation](../../../libs/rustok-events/docs/README.md)
- [Canonical Events implementation plan](../../../libs/rustok-events/docs/implementation-plan.md)
- [Platform event flow](../../../../docs/architecture/event-flow-contract.md)
