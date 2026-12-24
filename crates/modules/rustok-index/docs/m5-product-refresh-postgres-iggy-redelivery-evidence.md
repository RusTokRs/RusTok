# M5 Product refresh PostgreSQL/Iggy redelivery evidence

Status: `source_ready_maintainer_execution_pending`

## Purpose

`apps/server/tests/product_index_refresh_redelivery_postgres_iggy.rs` is the bounded host-backed evidence harness for the Product Index refresh consumer boundary. It composes the real external Iggy persistent consumer-group cursor with the production Product/ProductVariant PostgreSQL Index sources and the production `PostgresMutationStore`.

The source contract is:

```text
crates/modules/rustok-index/contracts/evidence/product-refresh-postgres-iggy-source.json
```

The source verifier is:

```text
scripts/verify/verify-index-product-refresh-redelivery-evidence.mjs
```

A successful source review or compile is not runtime evidence. The protected runtime claim remains pending until the maintainer runs the executable test against the approved PostgreSQL and external Iggy services without a skip.

On 2026-11-17, both scenarios passed twice locally against isolated PostgreSQL 16
and Iggy 0.9.0. The harness invokes the shared refresh handler directly.

On 2026-12-02, both scenarios passed in one run against isolated PostgreSQL 18.6
and Apache Iggy 0.10.0. The consumer explicitly left its group with manual commits.
The replacement received the same offset and exact bytes. The failed-ACK case kept
one applied Inbox row and then processed the next variant event. In the behind-source
case, the Inbox remained empty until the owner caught up and the redelivery applied.

On 2026-12-07, the current `mod-product` harness passed three tests with no skips
on disposable PostgreSQL 16.13 and Apache Iggy 0.10.0: apply-before-ACK redelivery
(including the behind-source fence and the next ProductVariant delivery), Product
publication through the Iggy journal without Outbox, and draining a legacy Product
Outbox row with its causal identity intact. Only the first test exercises the
broker redelivery and Index mutation path. The journal and drain tests exercise
explicit transport paths; they do not establish Events host profile selection or
admit production delivery.

In a separate current-source run on the same service versions,
`apps/server/tests/event_bus_runtime_guard.rs` passed local Outbox delivery,
configured Iggy delivery without Outbox, and return to Outbox after the Iggy
profile was drained. This exercises the Events host profile selection, not the
Product Index consumer. The forward and reverse fixtures used separate disposable
PostgreSQL clusters to isolate the cluster-wide journal replication slot.

## Transport-neutral Events → Index regression

The ProductVariant regression in the Distribution linked-target replay harness
uses real Events envelopes, the selected owner source and PostgreSQL Index
Inbox, with a test acknowledger instead of either delivery transport. A lost
acknowledgement leaves the newest mutation durable. Retrying the original
opaque token, then acknowledging a distinct Events occurrence for the same
revision, returns `Duplicate` for the same Index mutation. The Events IDs are
not Inbox mutation IDs. This regression does not exercise Iggy or Outbox.

## Required services

Provide explicit, evidence-scoped settings:

```text
RUSTOK_INDEX_PRODUCT_REFRESH_TEST_DATABASE_URL=postgresql://...
RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_ADDRESS=host:8090
```

Optional Iggy credentials must be supplied together:

```text
RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_USERNAME=...
RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_PASSWORD=...
```

The [isolated M7 runner](../../../../.github/workflows/index-m7-isolated-iggy.yml)
runs the Product/ProductVariant redelivery packet and the server SalesChannel
Events packet on one fresh GitHub-hosted VM. It uses local PostgreSQL 16.16
(two disposable databases) and the pinned Apache Iggy 0.10.0 release, with
loopback connections, no external endpoints or repository secrets, and no
kernel or container permission changes. It fails rather than admitting
a missing broker or a skipped test. The separate external runner and its
operator confirmation requirement are unchanged. Keep the M7 gate open
until the isolated runner has completed both packets on the candidate SHA.

There is intentionally no `DATABASE_URL`, localhost, default credential or default broker fallback. Missing PostgreSQL or Iggy settings makes a direct developer invocation report a skip and return successfully; such a skip must never be promoted as retained runtime evidence.

The first evidence boundary is external TCP/non-TLS only. TLS, authentication failure, failover and multi-replica rebalance behavior remain separate work.

## Isolation

Each scenario creates:

- one unique PostgreSQL schema;
- dedicated one-connection SeaORM pools with a session-local `search_path`;
- only the Channel, Product and Index migrations required by the production Product source path;
- one unique Iggy stream with one `domain` partition;
- the exact production consumer group `rustok-product-index-refresh`.

PostgreSQL cleanup drops only the unique schema. The harness does not call an unreviewed Iggy stream deletion API, so the broker must be disposable or have an operator-approved cleanup process.

## Local PostgreSQL verification

On base `650c08b8` plus the Events facade fixture update, both PostgreSQL-only
tests passed on disposable PostgreSQL 16.16 (`C.UTF-8`, UTF8), with logical WAL.
They cover journal publication without Outbox and draining legacy Outbox rows.
The server fixture was built with `mod-commerce,embed-storefront`.

The live broker case was not run: the repository-pinned Apache Iggy 0.10.0
server could not start because the local environment rejects `io_uring`.
The operator-approved external run remains pending.

## Scenario 1: PostgreSQL commit before interrupted broker acknowledgement

The harness advances the Product revision before the first Channel relation snapshot.
It loads Product and ProductVariant mutations through the production source registry and
publishes a locale refresh carrying the Product revision, followed by a variant refresh.
The first Product graph epoch is lower than the Product revision.

The harness opens the cursor through the same Events `ContractConsumer` facade as the server worker. After the Index commit, the first acknowledgement attempt stops at a test-only interlock before calling the broker. This models interruption before ACK without mutating or reconstructing the opaque `ContractEventDelivery`. After reconnect, the real facade acknowledges the original delivery.

The expected order is therefore:

1. receive canonical Product locale refresh from the exact production consumer group;
2. load the exact authoritative Product source key;
3. check the owner revision and apply the canonical source mutation UUID and graph epoch through `PostgresMutationStore`;
4. observe one `index_entities` row at the current source version and one `index_inbox` row in `applied` state;
5. stop the first acknowledgement attempt before sending it to the broker;
6. leave the first consumer group and close the transport without committing its outstanding offset;
7. reopen the same stream and production consumer group;
8. require the same broker offset, same typed envelope UUID and exact raw payload bytes;
9. process the redelivery through the same production source and mutation path;
10. require `IndexReplayMutationOutcome::Duplicate` and still exactly one applied inbox identity;
11. acknowledge successfully and receive the queued ProductVariant refresh at a greater broker offset;
12. apply ProductVariant as `rustok-product::product_variant@2` with `locale_key = ''` and one applied inbox identity.

This proves the intended cross-adapter recovery boundary without a second ingestion implementation.

## Scenario 2: authoritative source behind the owner event

A separate isolated scenario publishes a canonical locale refresh whose `source_version` is exactly one greater than the current authoritative Product source revision.

The generic source-refresh worker must return `SourceVersionBehind` before mutation persistence or broker acknowledgement. The harness requires no matching `index_inbox` row, then leaves the consumer group and closes the transport. The replacement group must read the same broker offset and exact raw payload bytes.
When the Product revision catches up, the same delivery applies the current graph epoch
and commits the broker offset.

This is the real-adapter evidence for the fail-closed source-version fence. Missing-source behavior remains separately covered by the generic source-refresh contract tests; this combined harness chooses the behind-source branch because it also proves the owner revision fence against a present authoritative source.

## Production parity

The static verifier pins the harness to the server worker and generic Index worker. It requires:

- exact topic `domain` and group `rustok-product-index-refresh`;
- exact `ProductIndexRefreshEvent` locale/variant mapping;
- the Events facade's opaque `ContractEventDelivery` as the acknowledgement token;
- `persist_index_source_refresh` with materialized schema/source/event registries and separate Events acknowledgement;
- production `PostgresMutationStore`;
- generic apply-before-ack ordering;
- no Product refresh DLQ/fallback path;
- no use or enabling of `RUSTOK_PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED` by the evidence harness.

The evidence harness is test-only and does not replace the server loop, retry policy, telemetry or deployment flag.

## Maintainer execution

```bash
node scripts/verify/verify-index-product-refresh-redelivery-evidence.mjs

RUSTOK_INDEX_PRODUCT_REFRESH_TEST_DATABASE_URL='postgresql://...' \
RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_ADDRESS='host:8090' \
RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_USERNAME='...' \
RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_PASSWORD='...' \
  cargo test --locked -p rustok-server \
  --no-default-features --features mod-product \
  --test product_index_refresh_redelivery_postgres_iggy \
  -- --nocapture --test-threads=1
```

The username/password pair may both be omitted when the disposable broker permits anonymous access.

## Standalone Product through the HTTP host

The separate `product_index_refresh_standalone_chain` test starts the Channel identity service,
the Product catalog service, the standalone Outbox relay, and the Axum host. It creates three
disposable PostgreSQL databases and uses a unique stream on a disposable Iggy broker. The test
provisions a tenant, the runtime-selected Index schemas through the Index registration API, and an
empty Flex snapshot in Product's local projection before startup. It does not exercise Flex refresh.

Fixture ownership follow-up (2026-12-24): the three databases are now acquired
exclusively under one `with_postgres_databases` supervisor. Each of the four
direct processes is registered before its readiness wait; the readiness probe
uses `PostgresChild::try_wait` without transferring cleanup ownership. On error,
panic or cancellation, the supervisor joins the worker, reaps all direct
children before closing pools and only then drops acquired databases. An
unconfirmed child exit retains the databases for recovery. This is a fixture
change, not new broker/host runtime evidence; repeat the existing maintainer
command below. The two historical execution results still describe their
original revisions.

An authenticated `UpdateProduct` call changes a localized title. The test checks that the pending
refresh names the committed root event and carries the exact Product revision from gRPC replay.
Once the relay starts, the host fetches the projection over gRPC and applies the mutation under its
canonical identity. The test checks the new title and absence of the Product row in the host
database, then checks the relay's dispatched state and the host consumer group's broker offset.

The fixture passed locally on 2026-11-17 against PostgreSQL 16 and Iggy 0.9.0 with loopback gRPC.
This result covers one localized Product update. The redelivery scenarios above remain separate.

On 2026-12-02 the fixture passed again on PostgreSQL 18.6 and Apache Iggy 0.10.0.
The current host startup used a private, generated four-purpose JWT keyring. The run
observed the committed Product title in the separately stored Index, verified its
applied inbox identity and source version, confirmed the owner Outbox dispatch,
and waited for zero lag on the host's persistent Iggy offset.

Build the three standalone executables with their `service` features:

```bash
cargo build --locked -p rustok-product -p rustok-channel -p rustok-outbox \
  --features rustok-product/service,rustok-channel/service,rustok-outbox/service \
  --bin rustok-product-catalog-service --bin rustok-channel-service --bin rustok-outbox-service
```

Point `RUSTOK_PRODUCT_INDEX_CHAIN_PRODUCT_BINARY`, `RUSTOK_PRODUCT_INDEX_CHAIN_CHANNEL_BINARY`,
and `RUSTOK_PRODUCT_INDEX_CHAIN_OUTBOX_BINARY` to those executables. Set
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to a disposable PostgreSQL instance with database creation
rights, and set the three `RUSTOK_INDEX_PRODUCT_REFRESH_TEST_IGGY_*` variables above for the
disposable broker. The broker stream is left for the disposable broker's teardown. Run:

```bash
cargo test --locked -p rustok-server --no-default-features --features mod-product,mod-social_graph \
  --test product_index_refresh_standalone_chain -- --ignored --nocapture
```

The headless host build includes `mod-social_graph` to satisfy the compiled registry's dependency
contract with the Social Graph package manifest.

## Manual GitHub Actions runner

The repository also provides a maintainer-owned manual runner:

```text
.github/workflows/index-product-refresh-redelivery-evidence.yml
```

The workflow is `workflow_dispatch` only. It requires the non-secret confirmation choice `execute`, reads only the evidence-scoped PostgreSQL/Iggy GitHub secrets named above, uses read-only repository permissions and `persist-credentials: false`, and never sets `RUSTOK_PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED`.

The runner performs a fail-fast preflight before invoking the harness. Missing PostgreSQL/Iggy endpoints, an incomplete username/password pair, or missing explicit confirmation makes the workflow fail before the test starts. This is intentionally different from a direct developer invocation, where absent settings can produce a source-friendly skip.

The manual workflow source is not runtime evidence. A promotable runtime claim still requires a completed successful manual run of the exact reviewed workflow and source commit against operator-approved external services, followed by retained run metadata/evidence review.

## Non-claims

Even after a successful external execution, this packet does not claim a distributed PostgreSQL/Iggy transaction, physical exactly-once broker delivery, Product-specific DLQ behavior, partition-wide replay, storefront cutover, multi-replica rebalance guarantees, or TLS/auth/failover coverage.
