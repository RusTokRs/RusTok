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

### Historical journal subscription adoption

For same-route generation-1 Events adoption, Social Graph exposes an
offline owner settlement adapter. It requires the canonical group to remain
paused at its exact route/admission generation, verifies owner and neutral
receipt obligations and physical coordinates, and requires a saved
coordinated drain observation matching the freshly observed broker
boundary. It does not reserve a successor, retire the namespace or reopen
admission. Events owns global settlement and the durable subscription
inventory; Social Graph owns its own receipt and admission evidence.
See [server adoption procedure](../../../../apps/server/docs/event-transport.md#historical-subscription-adoption).
Live adoption verification remains pending.

### Live journal owner transition evidence

The isolated `event-journal-postgres-evidence.yml` workflow includes
`social_graph_owner_rebind_preserves_projection_and_physical_admission`
in `tests/index_journal_rebind_postgres_iggy.rs`. It uses real owner,
Index, connector and journal migrations, a disposable logical WAL slot
and distinct broker streams. It projects one relation revision per generation
through the selected physical group, checks refusal before the atomic release
and for an incorrect observation, then verifies global successor settlement
and retained owner completion evidence. [CI run 48961193322](https://github.com/RusTokRs/RusTok/actions/runs/48961193322)
passed the ten existing cases but could not compile the source-route CLI:
SHA-256 0.11 digest arrays do not implement `LowerHex`. The CLI now encodes
individual bytes as two lowercase hexadecimal digits; the exact-byte digest
regression remains applicable. The new live owner case has not yet executed.
This is not evidence of a combined Forum/Module Build cutover or of Social
Graph retirement.
