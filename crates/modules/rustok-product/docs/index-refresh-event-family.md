# Product Index refresh typed event family

Status: `canonical_digest_verified_runtime_admission_pending`.

## Admission basis

The canonical event-contract digest covers this sealed family. Index CI
regenerates the digest and rejects a change to the committed artifact; its
canonical test also checks both Product refresh envelope shapes, registered
fields, and the separation of identity and causation from the payload.

On base `3eca6986` plus the wire regression, the generator matched the
committed artifact byte for byte and all 15 canonical contract tests passed.
No digest update was needed.

## Family

The closed `product_index_refresh` typed family has schema version `1` and exactly two event types:

```text
product.index.locale_refresh_requested
product.index.variant_refresh_requested
```

`LocaleRefreshRequested` contains only:

```text
product_id
locale
source_version
```

`VariantRefreshRequested` contains only:

```text
product_id
variant_id
source_version
```

`source_version` is the positive Product owner revision retained by the immutable refresh ledger and must fit the
positive PostgreSQL `int64` range. Locale is non-empty, bounded to 128 bytes, and carries no leading/trailing
whitespace.

## Identity and causation

The payload deliberately excludes tenant, actor, delivery identity and causation. The existing Product canonical
writer remains authoritative:

```text
id = correlation_id = refresh_id
causation_id = root_event_id
tenant_id = ledger tenant_id
actor_id = actor recorded with the root event
```

The writer uses Product-owned causal evidence captured with the root event and
requires the same tenant and Product before publishing. The [canonical writer
contract](index-refresh-canonical-writer.md) covers legacy Outbox drain behavior.

## Product factory

`CanonicalProductIndexRefreshEventFactory` is the concrete Product-owned implementation of the existing
`ProductIndexRefreshEventFactory` relay seam. It maps immutable locale and variant ledger records directly to the
sealed `rustok-events::ProductIndexRefreshEvent` variants.

`ProductIndexRefreshContract` is implemented for that family inside `rustok-product`; its target projection is the
same fact set the canonical writer already compares against each ledger row. The relay still publishes at most one
row per explicit call and advances its durable cursor in the same transaction as the write-once Events handoff.

No new loop, scheduler, retry owner, broker consumer, acknowledgement path or Index mutation route is introduced.

## Wire compatibility

This is the first and only repository-owned Product Index refresh typed family. There is no legacy decoder,
parallel v2 family, fallback payload, dual publication path or format compatibility layer. Future pre-release
changes replace the canonical contract in place unless an explicit external compatibility bridge is approved.

The old source-test-only event-domain string `product.index.product-locale-refresh-v1` is not adopted as the new
wire type. The canonical family carries schema version structurally through `EventContract`, consistent with the
rest of `rustok-events`, rather than embedding a format version in the event name.

## Remaining runtime evidence

Distribution registers both exact Product and ProductVariant refresh routes.
The server adapter uses the generic `IndexSourceRefreshEventWorker`, which
commits before acknowledgement. [Live Iggy redelivery
evidence](../../rustok-index/docs/m5-product-refresh-postgres-iggy-redelivery-evidence.md)
is still a separate gate. The wire checks do not authorize a Storefront cutover.

## Verify the contract

```bash
node scripts/verify/verify-event-contract-digest-admission.mjs
cargo run --locked -p rustok-events --example event_contract_digests -- --write
git diff --exit-code -- crates/libs/rustok-events/contracts/event-contract-digests.json
cargo test --locked -p rustok-events --test canonical_contracts
node scripts/verify/verify-index-product-refresh-event-family.mjs
```
