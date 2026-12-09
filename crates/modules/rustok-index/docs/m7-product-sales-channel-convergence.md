# M7 Product-to-SalesChannel automatic convergence

Status: `isolated_postgres_16_14_passed_serving_admission_pending`.

## Selected boundary

The canonical Product Index relation has separate durable facts for membership, complete Product
mutation ordering, freshness, automatic owner-change convergence, and materialized query admission.
This separation prevents a freshness-only observation from fabricating relation membership or a new
Product schema.

Product owns:

- append-only visibility-change requests;
- tenant visibility cursor;
- Channel-generation checkpoint as an opaque numeric watermark;
- in-progress tenant sweep generation and Product keyset cursor;
- lease, retry availability, attempt count, and bounded last-error marker.

Channel continues to own `channel_index_identity_generations`. Distribution is the only layer that reads
both owners and invokes the existing exact resolver.

## Generic ModuleWork composition

The selected distribution registers `product_sales_channel_relation_convergence` through the generic
`ModuleWorkRegistrations` contract only when both Product and Channel runtime markers are present.
No Product or Channel module owns a background task and no host-side switch understands their storage.

One claim cycle is bounded:

- discover at most one due tenant;
- claim exactly one tenant lease under Product-owned `FOR UPDATE` state;
- process either one exact Product visibility request or one 64-Product convergence page;
- call the existing exact resolver for each Product in that bounded page;
- commit one durable request/sweep checkpoint or retain the claim for retry.

There is no `tokio::spawn`, worker-local infinite loop, outbox family, broker topic, or new Product typed
Index event in this path. The deployment-owned `ModuleWorkScheduler` provides the existing lifecycle.

## Visibility changes

A Product INSERT or canonical `channel_visibility` change appends a Product-owned convergence request
after Product BEFORE triggers have produced the final metadata and `index_revision`.

Unrelated Product metadata changes do not enqueue relation work. Requests are consumed in tenant
sequence order. The worker resolves current Product owner state, so an older queued request is safe and
a later queued revision remains a durable idempotent follow-up.

Product deletion before request execution is terminal for that exact request: the Product no longer has
a live relation to publish, and hard-delete replay is already independent of freshness witnesses.

Rejected Product owner data is isolated rather than allowed to poison the ordered queue. Invalid
visibility, an oversized allowlist, or too many resolved Channel targets complete the exact request
without a freshness witness. That Product remains fail-closed in canonical source/query admission. A
later Product correction appends another exact request; a Channel-side correction advances Channel
identity generation and starts another tenant sweep.

## Channel identity changes

The work source compares current Channel generation with the Product-owned completed checkpoint. A
missing checkpoint forces a baseline sweep. A newer Channel generation starts a bounded tenant sweep
with a fixed generation and Product UUID keyset cursor.

A rejected Product does not head-of-line block later valid Products in the same tenant. The convergence
page leaves that Product stale, continues the remaining exact resolver calls, and checkpoints the
bounded page. Retryable concurrency/storage/relation/freshness errors still stop the page and preserve
its durable cursor for retry.

A Channel change during the pass cannot be lost. The old pass may complete, but it checkpoints only the
generation it started with; the newer current generation remains ahead and schedules another pass.

## Multi-host and restart behavior

Due discovery is intentionally read-only and may race across hosts. The Product-owned state row is the
authority: `FOR UPDATE` claim plus lease token allows only one durable claimant. An expired lease is
reclaimable; exact request cursor and tenant sweep cursor survive restart.

The DDL state guard mirrors the service state machine and prevents direct SQL from skipping requests,
forging a completed Channel checkpoint, changing an in-progress sweep generation, resetting a partial
sweep cursor, or deleting state. Partial cursors advance strictly by Product UUID; terminal completion
clears the cursor only while checkpointing the exact sweep generation.

## Admission boundary

Automatic relation convergence is now source complete. It closes the previous requirement that an
external caller manually invoke Product relation reconciliation after Product visibility or Channel
identity changes, while isolating rejected Product owner data from valid tenant progress.

The separate materialized/query freshness fence is also source complete. Product root queries compare
materialized `projection_epoch` with current Product projection/revision, live locale identity, relation
freshness, current Channel generation, and the visibility-request watermark before user
filter/order/cursor/limit/exact-count semantics. Therefore an already-produced stale mutation can land
in Index storage without becoming query-authoritative.

The isolated PostgreSQL execution evidence does not authorize Storefront cutover. The Storefront
remains on the owner-backed path.

## Retained PostgreSQL convergence packet

`crates/modules/rustok-distribution/tests/product_channel_convergence_postgres.rs` is the retained
packet for the convergence state machine. It uses two independent generic
`ModuleWorkScheduler` hosts and the production Product/Channel/Index storage/runtime path.

The packet retains assertions for:

- live-lease exclusion and reclaim after lease expiry;
- restart continuation without resetting the Product visibility cursor;
- malformed Product isolation while later valid Products still receive current freshness;
- Product visibility `alpha -> beta` after source read, including physical stale Index materialization,
  relation/projection advancement, query exclusion, and corrective current mutation;
- Channel generation change with unchanged unrestricted UUID membership, where only freshness advances
  and the same materialized Product becomes admissible again;
- Channel generation change with changed restricted membership, where relation/projection advance and
  the old Index row stays inadmissible until the current Product mutation is applied.

Detailed packet contract:
[M7 Product visibility / Channel identity convergence PostgreSQL harness](./m7-product-channel-convergence-postgres-harness.md).

This packet passed the [isolated run](#isolated-postgresql-1614-execution).

## Retained Channel identity-transition packet

`crates/modules/rustok-distribution/tests/product_channel_identity_transitions_postgres.rs` is the separate
retained packet for Channel create/delete/tenant-move/delete-recreate identity
semantics.

It retains evidence that:

- Channel create and delete advance the tenant Channel generation and, when unrestricted Product UUID
  membership changes, advance both Product `relation_epoch` and `projection_epoch`;
- a Channel tenant move advances both old and new tenant generations, removes membership from the old
  tenant Product, adds the same Channel UUID to the new tenant Product, and requires current Product
  projection mutations on both sides before query authority returns;
- delete + recreate of the same Channel UUID/canonical slug before convergence advances Channel
  generation twice but produces the same final Product membership, so relation/projection do not
  advance; only the freshness witness advances and the same materialized Product row becomes
  query-admissible again without a Product mutation;
- tenant scope remains isolated while the other tenant changes.

Detailed packet contract:
[M7 Product / Channel identity-transition PostgreSQL harness](./m7-product-channel-identity-transitions-postgres-harness.md).

This packet passed the [isolated run](#isolated-postgresql-1614-execution).

## Isolated PostgreSQL 16.14 execution

On 2026-12-09 the retained Distribution tests ran against disposable PostgreSQL 16.14,
UTF8, libc `C.UTF-8`, on commit `b790ec1efa157827e701afa44e2ddf875aa8275f` plus this change's
test-only Flex dependency. The dependency declares the existing Flex fixture helper without
enabling the optional Flex module in a production Distribution build. The same
`cargo test --locked -p rustok-distribution --features mod-product` command, with the six
`--test` targets below and an explicit `RUSTOK_INDEX_TEST_DATABASE_URL`, reproduces the scope:

| Integration test binary | Observed result |
| --- | --- |
| `product_materialized_query_freshness_postgres` | Delayed Product mutation and deleted-locale query fences passed. |
| `product_channel_convergence_postgres` | Visibility changes, generation sweeps, lease takeover, and restart passed. |
| `product_channel_identity_transitions_postgres` | Channel create/delete, tenant move, and delete/recreate passed. |
| `product_linked_target_availability_equivalence_postgres` | Linked-target availability, filter/order/count parity, and query runtime restart passed. |
| `product_linked_target_recreate_postgres` | Linked-target delete/recreate preserved monotonic revisions and failed closed on stale targets. |
| `product_linked_target_replay_redelivery_postgres` | Checkpoint failure, duplicate retry, and delayed stale-target application passed. |

Each binary ran one passing test, with no ignored tests or database skips. This uses the
embedded owner readers and a disposable database, not mounted Storefront traffic, broker
acknowledgement, production load, or the standalone gRPC release profile.

## Separate gRPC owner execution

On 2026-12-09, commit `135b5a0c48ff21f77593ade4550a31cdb1adeca8` also ran the
retained owner fixtures on disposable PostgreSQL 16.14, UTF8, libc `C.UTF-8`.
The test profile ran actual Product, Channel, and Taxonomy processes on loopback,
with separate owner databases. This packet did not mount a Storefront router.

| Fixture | Observed result |
| --- | --- |
| [`index_identity_postgres`](../../rustok-channel/tests/index_identity_postgres.rs) | Internal and gRPC identity observations agreed on generation and membership. |
| [`channel_convergence_service_postgres`](../../rustok-product/tests/channel_convergence_service_postgres.rs) | Product did not advance while Channel was unavailable, resumed its saved sweep across restarts, and used the bounded locale replay port. |
| [`flex_schema_projection`](../../rustok-product/tests/flex_schema_projection.rs) | Catalog list scope and projection passed, including Product SQL cancellation under a held lock. Product read tags via standalone Taxonomy and returned an explicit dependency failure after it was stopped. |
| [`owner_read`](../../rustok-taxonomy/tests/owner_read.rs) | Passed the cross-owner read and credential checks. The cancellation fixture observed the real PostgreSQL wait end before the lock was released and verified connection recovery. |

Together these four binaries reported 11 passing tests, including their ordinary
non-PostgreSQL cases. Run them with each owner's `service` feature and
`--include-ignored --test-threads=1`. Set `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to an
isolated PostgreSQL admin URL and `RUSTOK_TAXONOMY_GRPC_CANCELLATION_DATABASE_URL`
to a separate clean database on that instance. Pass the built service binaries via
`RUSTOK_PRODUCT_CHANNEL_TEST_CHANNEL_BINARY` and `RUSTOK_TAXONOMY_TEST_SERVICE_BIN`.
The separate [Distribution variant replay test](../../rustok-distribution/src/product_index/variant_replay_postgres_tests.rs)
also passed with the fully migrated owner database and a different Index database
with no Product variant table. Through the actual Product gRPC service it checked
credential/tenant isolation, paged reads, versioned updates, rejection of a
refresh while the owner was behind, and application of the retained variant
tombstone after deleting its owner Product. This test passes on the same
PostgreSQL profile using `RUSTOK_PRODUCT_VARIANT_REPLAY_TEST_BINARY` and
`standalone_product_variant_replay_materializes_in_a_separate_index_database`.

These tests qualify the listed operations, not a fully materialized Storefront page. The Product gRPC contract still does not expose bounded tag and
card-detail enrichment for a page already selected by Index. In particular, do
not synthesize values, make another root list read, or reconstruct an embedded
provider to fill those fields. Complete parity and release admission remain open.

## Remaining M7 admission

- review/admit the isolated execution evidence under the release process;
- admit canonical Product typed events/routes only after event-contract digest verification;
- prove complete Product/Variant/Channel query parity, including linked-target availability;
- move Storefront traffic only after readiness, equivalence, convergence, and materialized-freshness
  evidence pass.

## Maintainer verification

```bash
cargo test -p rustok-distribution --features mod-product --test product_materialized_query_freshness_postgres -- --nocapture
cargo test -p rustok-distribution --features mod-product --test product_channel_convergence_postgres -- --nocapture
cargo test -p rustok-distribution --features mod-product --test product_channel_identity_transitions_postgres -- --nocapture
node scripts/verify/verify-index-product-materialized-query-freshness-postgres-harness.mjs
node scripts/verify/verify-index-product-channel-convergence-postgres-harness.mjs
node scripts/verify/verify-index-product-channel-identity-transitions-postgres-harness.mjs
node scripts/verify/verify-index-product-materialized-query-freshness.mjs
node scripts/verify/verify-index-product-channel-relation-convergence.mjs
node scripts/verify/verify-index-product-channel-relation-freshness.mjs
node scripts/verify/verify-index-product-channel-relation-resolver.mjs
node scripts/verify/verify-index-query-contract.mjs
cargo check -p rustok-product --all-targets
cargo check -p rustok-distribution --features mod-product --all-targets
git diff --check
```
