# rustok-events-module

## Purpose

`rustok-events-module` is the cycle-free RusToK runtime and manifest adapter
for the event capability. Canonical event contracts remain in
`rustok-events`; the host composes the selected delivery implementation.

## Responsibilities

- Register the required `events` core module. The current host profiles both require Outbox.
- Own the Events module manifest and module-owned Leptos/Next admin packages.
- Preserve the dependency direction when `rustok-core` consumes event
  contracts.
- Delegate concrete runtime readiness to the host event runtime.

## Interactions

- Depends on `rustok-core` for module registration.
- Provides the module identity for the delivery selector. The host assembles
  the transport and the Iggy Connector supplies broker configuration.
- Publishes no migrations of its own.

## Entry points

- `EventsModule`
- `rustok-module.toml`
- `admin/`
- `next-admin/`

## Known Limitations / Pending Implementation

The current Iggy profile still uses the Outbox transaction writer, relay, and
consumer source evidence. A standalone Iggy profile is tracked in the
[separate delivery profiles decision](../../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md).
Its target database matrix is PostgreSQL for both profiles and SQLite
for Outbox. The existing profile selector activates the current runtime
until the coordinated cutover is ready.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See the [local module contract](docs/README.md), the
  [adapter implementation plan](docs/implementation-plan.md), and the
  [canonical Events capability plan](../../libs/rustok-events/docs/implementation-plan.md).
