# rustok-events-module

## Purpose

`rustok-events-module` is the cycle-free RusToK runtime and manifest adapter
for the required Events delivery capability. Canonical contracts remain in
`rustok-events`; this module exposes profile control and publisher resolution.
Outbox and Iggy are alternative backends; the host composes and supervises
one admitted route, not parallel publication pipelines.

## Responsibilities

- Register the required `events` core module independently of the selected delivery route.
- Own the Events module manifest and module-owned Leptos/Next admin packages.
- Preserve the dependency direction when `rustok-core` consumes event
  contracts.
- Resolve the admitted transactional publisher and expose route-specific diagnostics.
  Database publisher resolution constructs a strict Core bus even when the
  dependency graph includes test fallback. The runtime publisher preserves
  an already selected host writer; otherwise it uses the same strict database
  resolver. Outbox and Iggy admission rules remain unchanged.
- Expose committed SQL intake and durable consumer acknowledgement through the selected delivery backend.
- Own physical DLQ observer configuration, profile admission and read-only scanning for the historical Iggy route.
- Own Iggy connector open/close operations. The serving host resolves settings
  and calls `open_iggy_transport_with_cleanup_evidence` under its tracked
  startup task; the Events adapter distinguishes a clean stop from an
  unsuccessful or timed-out close of an opened but unpublished connector.
  The host records incomplete cleanup in its lifecycle instead of bypassing
  Events or treating it as a clean stop. `close_iggy_transport` also handles
  compensation when admission fails after opening.
- Own the acknowledged module-event dispatcher and durable completion receipts; `rustok-iggy` remains the broker transport/cursor implementation and does not execute business handlers.
- Own the acknowledged local SQL delivery target and its failure accounting; the host binds module listeners and supervises workers.
- Delegate concrete runtime readiness and worker lifecycle to host composition.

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

The admin selector offers Outbox and standalone Iggy. Future backends (e.g.
RabbitMQ) must integrate behind Events; no such profile exists today. Current
server builds still link both and the shipped manifest requires Outbox;
single-backend composition remains open in the adapter plan. Iggy requires PostgreSQL
with an initialized journal. Outbox supports SQLite and PostgreSQL. See the
[operator guide](../../../apps/server/docs/event-transport.md)
and the [separate delivery profiles decision](../../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md).

The offline retired-host completion compaction path preserves publication
identity and exact evidence; it does not expire shared owner/neutral receipts.
Publication now also checks permanent cross-profile UUID witnesses and
the journal's retirement state before new Outbox work is admitted. See the
[final cutover verification checklist](../../../apps/server/docs/event-transport.md#final-cutover-verification-publisher-exclusion-and-checkpoint-finality).
Full PostgreSQL and end-to-end broker execution remain pending.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See the [local module contract](docs/README.md), the
  [adapter implementation plan](docs/implementation-plan.md), and the
  [canonical Events capability plan](../../libs/rustok-events/docs/implementation-plan.md).

Relay worker supervision uses the [selected portable Outbox runtime](../rustok-outbox/ports/README.md); the Events delivery graph composes the actual route and owner instance.
