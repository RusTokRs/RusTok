# Product Index refresh durable relay step

Status: `source_complete_typed_family_digest_verified_runtime_admission_pending`.

## Purpose

Product owns two append-only Index refresh ledgers:

- localized Product identities;
- ProductVariant identities with their parent Product.

The canonical writer validates one ledger row and its Product-owned causal evidence before
publishing a sealed contract through Events. The relay step processes one row per call.

The typed relay uses `ProductIndexRefreshEvent` plus `CanonicalProductIndexRefreshEventFactory`.
The committed digest and the exact event wire shapes are checked by Index CI.

## Durable cursor

`product_index_refresh_relay_cursors` stores one row per `(tenant_id, stream_kind)` where
`stream_kind` is exactly `locale` or `variant`.

The cursor:

- starts at sequence `0`;
- cannot move backwards;
- cannot change tenant or stream identity;
- cannot be deleted;
- is locked with `FOR UPDATE` before publication;
- advances only in the same transaction as the canonical Events write.

The table is Product-owned. It is not an Iggy consumer cursor and does not replace the global
outbox relay lifecycle.

## One-step algorithm

`ProductIndexRefreshRelayStep` exposes:

- `publish_next_locale(tenant_id)`;
- `publish_next_variant(tenant_id)`.

Each explicit call:

1. reads the current durable cursor;
2. requests at most one immutable ledger row after that cursor through the existing bounded source;
3. starts a Product transaction and locks the exact tenant/stream cursor;
4. returns `CursorAdvanced` without publication when another caller already advanced the cursor;
5. returns `Idle` when no row existed at the observation point;
6. asks `ProductIndexRefreshEventFactory` to build the sealed Product event;
7. invokes `ProductIndexRefreshCanonicalWriter`;
8. advances the cursor with an expected-value fence;
9. commits the event handoff and cursor together.

The ledger is append-only, so reading the candidate before locking the cursor does not permit the
candidate facts to change. A concurrent append after an idle observation is handled by the next
explicit step.

## Identity and atomicity

For a published row:

```text
envelope id = correlation id = ledger refresh_id
causation id = ledger root_event_id
relay cursor = ledger sequence_no
```

A crash before commit retains neither the event handoff nor cursor movement. A crash after commit
retains both. Exact write-once admission remains an additional fail-closed guard, not a substitute
for the transactional cursor.

Concurrent callers may observe the same candidate before taking the lock. Only the caller whose
observed cursor still matches the locked cursor may publish it. Later callers receive
`CursorAdvanced` and can retry from the returned sequence.

## Typed factory boundary

`ProductIndexRefreshEventFactory` has separate associated event types and builders for locale and
variant rows. Both associated types must implement `ProductIndexRefreshContract`, which itself
extends the sealed platform `EventContract`.

`CanonicalProductIndexRefreshEventFactory` is now the concrete Product-owned implementation. It
maps locale records to `ProductIndexRefreshEvent::LocaleRefreshRequested` and variant records to
`ProductIndexRefreshEvent::VariantRefreshRequested`. Both variants expose only the exact target
facts already checked by `ProductIndexRefreshCanonicalWriter`.

The relay therefore does not accept arbitrary JSON, raw event-type strings or unrelated typed
families.

## Ownership limits

The relay step does not:

- run a loop, timer, scheduler or spawned task;
- own a lease or retry schedule;
- dispatch directly to local delivery or Iggy;
- acknowledge a broker message;
- mutate Product ledger rows;
- write Index entities or links;
- construct an `IndexMutation`;
- expose a public repair transport;
- alter the concrete-repair evidence gate.

Delivery after commit belongs to the selected Events profile. The standalone daemon
supplies the same Events writer to its command runtime and its Index refresh step.
`ProductIndexRefreshRelayStep::with_event_bus` requires Product-owned causal
evidence. `ProductIndexRefreshRelayStep::for_outbox_drain` can recover the root
actor from historical Outbox rows while that route drains. Before admitting the
Iggy journal, finish those legacy rows and the resulting Outbox deliveries.
Iggy startup checks the pending cursor ranges of the configured refresh tenants.

## Wire-contract admission

The [typed family contract](index-refresh-event-family.md) defines the
payload, envelope identity and canonical digest verification. Runtime broker
evidence remains separate from the wire check.

## Maintainer verification

```bash
node scripts/verify/verify-event-contract-digest-admission.mjs
cargo run --locked -p rustok-events --example event_contract_digests -- --write
node scripts/verify/verify-index-product-refresh-event-family.mjs
node scripts/verify/verify-index-product-refresh-relay-step.mjs
cargo check -p rustok-events --all-targets
cargo check -p rustok-product --all-targets
git diff --check
```

The [canonical writer contract](index-refresh-canonical-writer.md) defines the
causal evidence migration and legacy drain behavior.
