# Social Graph Documentation

## Purpose

`rustok-social-graph` is the tenant-scoped owner for social relationships (block, mute, follow) and relation-state events.

## Scope

- Directional relationships: follow, block, mute;
- Idempotent command receipts and relation mutation transactions;
- Authoritative event publishing (`social_graph.relation.state_changed`).

## Integration

- Transactional event publication through the host-selected Events writer;
- The optional Index worker opens its Events `ContractConsumer` through
  `EventRuntime` only after owner-specific retention preparation; the handle
  remains in the server worker and is never attached to the domain processor.
  Social Graph owns projection, idempotency, semantic DLQ receipts and terminal
  decisions. Events owns the connection, cursor and physical send/ACK. The
  processor invokes Events-supplied publication and acknowledgement callbacks
  only after durable result checks. Standalone Iggy uses owner receipts and
  broker offsets. The transitional `outbox_iggy` route also records the
  source-row acknowledgement for Outbox retention. The neutral poison receipt
  is still claimed before publication and marked published before source
  acknowledgement; ambiguous sends require reconciliation rather than
  automatic replay;
- Neutral read/write ports consumed by GraphQL, Profiles, and Notifications.

## Verification

- `cargo test -p rustok-social-graph`
- `cargo xtask module validate social_graph`

## Related documents

- [Crate README](../README.md)
- [Implementation Plan](./implementation-plan.md)
- [Index poison receipt observer](./index-poison-receipt-observer.md)
- [Receipt cleanup CLI](./receipt-cleanup-cli.md)
