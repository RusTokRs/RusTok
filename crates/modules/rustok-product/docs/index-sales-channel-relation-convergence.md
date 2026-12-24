# Product-SalesChannel relation convergence

Status: `source_complete_runtime_evidence_pending`.

## Purpose

Product-to-SalesChannel relation membership and its freshness witness already fail closed when Product
visibility or tenant Channel identity changes. That source-admission fence is safe, but without a
durable trigger a caller still had to notice the owner change and invoke the resolver.

This contract adds Product-owned durable convergence state while preserving module ownership:

- Product owns visibility-change requests, lease/checkpoint state, and retries;
- Channel owns only its tenant-scoped opaque identity generation;
- Product owns the common resolver and execution of a claimed item;
- Distribution provides the embedded snapshot and registers it with the general worker scheduler;
- [standalone Product](../README.md#standalone-channel-convergence) reads Channel over its identity
  port, then claims the same durable Product work for each configured tenant.

The store enforces the persisted retry time in both profiles. Standalone
discovery can poll Channel before the next claim becomes eligible.

## Visibility request ledger

`product_sales_channel_index_relation_convergence_requests` is append-only and tenant ordered. Product
INSERT or a canonical `channel_visibility` change appends:

- tenant identity;
- Product identity;
- the final positive Product `index_revision` observed after Product BEFORE triggers;
- a tenant-local sequence.

The trigger intentionally ignores unrelated Product metadata changes. The durable cursor advances one
retained sequence at a time, so direct SQL cannot skip an earlier request.

Migration `m20261117_000044_order_product_channel_convergence_commits` serializes
sequence allocation before inserting requests for the same tenant. It schedules
one full sweep for each tenant whose cursor had advanced before the migration.
An in-progress sweep resumes first. The repair uses the current Channel
generation and preserves the visibility cursor.

The worker reconciles the Product's **current** owner state. A queued older revision is therefore safe:
if a newer visibility request arrived meanwhile, the first reconciliation may already satisfy it, and
the newer retained request is still consumed in order as an idempotent follow-up.

A Product deleted before its request is processed is also safe: the worker treats owner absence as a
completed exact request because hard-delete replay removes the graph and does not require live relation
freshness.

A rejected Product owner contract also cannot permanently block the tenant request queue. Invalid
visibility, an oversized visibility allowlist, or too many resolved Channel targets complete that exact
request without creating a freshness witness. The Product therefore remains individually fail-closed
at source admission. Correcting Product visibility appends a new exact request; a Channel-side fix such
as reducing the resolved identity set advances Channel generation and schedules a new tenant sweep.

## Channel generation sweep

`product_sales_channel_index_relation_convergence_state` retains one tenant checkpoint.
`channel_identity_generation = NULL` means that the baseline tenant sweep has never completed. A
positive or zero completed value is the last Channel identity generation for which the tenant was
boundedly traversed through exact Product resolver calls.

When current Channel generation is newer, the worker starts a durable sweep with:

- `sweep_generation` fixed for that pass;
- `sweep_after_product_id` as the bounded keyset cursor;
- at most 64 Products per work item.

One rejected Product does not head-of-line block valid Products later in the tenant. The sweep skips the
rejected Product after leaving it source-stale, then continues exact reconciliation for the remaining
bounded page. Retryable concurrency/storage/relation/freshness errors still stop the page and preserve
the same durable cursor for retry.

If Channel identity changes again during the sweep, the running pass still finishes against its fixed
checkpoint generation. Individual Product resolutions observe current owner facts. After the old pass
commits, the current Channel generation remains ahead of the completed checkpoint and another full pass
is due. No Channel generation is silently skipped.

## Lease and retry contract

One tenant state row owns the lease. Claims use `FOR UPDATE`; competing hosts may discover the same
tenant, but only one receives the durable lease. The lease is bounded to five minutes.

Each claimed work item either:

- completes one exact visibility request;
- completes one bounded tenant sweep page;
- records a retry delay while preserving the request/sweep checkpoint; or
- loses the lease, after which the retained state remains authoritative.

Retryable resolver/storage races are delayed for five seconds. Rejected Product owner data is isolated
from tenant progress rather than forming a permanent head-of-line blocker. An expired lease can be
reclaimed without losing the retained cursor.

The Product DDL guard also enforces the state machine directly:

- state starts only from the canonical empty checkpoint;
- visibility cursor advances exactly one leased retained request;
- in-progress sweep generation cannot change;
- partial sweep cursor advances strictly while completing a leased page;
- terminal sweep completion clears its cursor while checkpointing that exact generation;
- completed Channel generation can advance only by completing that exact leased sweep;
- lease acquisition advances attempt count exactly once;
- state cannot be deleted.

## Runtime composition

`rustok-distribution::product_index::channel_relation_convergence` registers one
generic `ModuleWorkRegistration` only when both Product and Channel are selected. The host's existing
`ModuleWorkScheduler` supplies the polling lifecycle; the bridge itself owns no `tokio::spawn`, sleep
loop, broker cursor, or event family.

The work source performs one read-only, bounded due-tenant discovery. The Product-owned convergence
store then performs the real `FOR UPDATE` claim, so duplicate discovery across hosts is harmless.

## What this closes

This closes the previous **manual relation convergence** gap:

- Product visibility changes are durable exact requests;
- Channel identity changes are detected by comparing current generation with a durable tenant
  checkpoint;
- rejected Product owner data is isolated without making that Product source-admissible;
- crashes and concurrent hosts retain request/sweep progress;
- the existing freshness witness is automatically re-established by bounded resolver work for valid
  Products.

## What remains open

This does **not** make Index materialization atomic with owner changes. A Product source page can still
be read under a valid witness, then a Channel identity change can commit before that already-produced
Index mutation is applied. Automatic convergence will repair the relation, and the next source read
fails closed, but an already-applied materialized record needs an explicit query/materialized freshness
fence or retained evidence proving an equivalent admission boundary before authoritative Storefront
cutover.

Still required:

- retained PostgreSQL multi-host, lease-expiry, retry, rejected-Product isolation, visibility,
  Channel-generation, delete/recreate, and restart evidence;
- materialized/query freshness admission for the source-read -> mutation-apply window;
- canonical Product typed event admission after event-contract digest verification;
- complete Product/Variant/Channel query parity and Storefront cutover evidence.

## Maintainer verification

The standalone PostgreSQL fixture passed with separate Product and Channel
processes and databases. It checked startup during a Channel outage, resuming
a partially completed sweep, a Channel generation change, reuse of the exact
visibility queue, and recovery of a historical cursor gap.

Set `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to a disposable PostgreSQL connection
with database creation privileges and `RUSTOK_PRODUCT_CHANNEL_TEST_CHANNEL_BINARY`
to the compiled `rustok-channel-service` path.

```sh
cargo test -p rustok-product --features service --test channel_convergence_service_postgres -- --ignored
```

### Supervised fixture follow-up (2026-12-24)

The existing standalone scenario now acquires Product and Channel databases as
one group through `with_product_postgres_databases`, backed by
`rustok-test-utils::postgres_fixture::with_postgres_databases`. Product alone
receives its real owner migrations; the Channel database keeps its independent
setup. Each Product restart and the Channel service are direct registered
children. Readiness and convergence still race process exit against the original
10- and 35-second deadlines. Intentional outages await process termination before
the next phase. The supervisor cancels and joins the worker, reaps all children,
closes both owners' pools, and removes only databases it successfully created.
An uncertain reap retains both databases rather than dropping one while a service
may still use it. No service or broker is mocked.

The same Product fixture helper now serves the 16 single-database owner tests
in `postgres_migrations`, `postgres_facet_counts`, and
`index_channel_observation_postgres`, with unchanged migration prerequisites
and owner assertions. The [scoped Product owner workflow](../../../../.github/workflows/product-postgres-owner-contract.yml)
runs 15 smaller actual PostgreSQL tests, excluding the explicit
one-million-product query plan case, and type-checks the standalone harness
without starting it. The standalone Channel binary case and scale test remain
maintainer-run:

```sh
cargo test --locked -p rustok-product --test postgres_migrations --test postgres_facet_counts --test index_channel_observation_postgres -- --ignored --test-threads=1 --skip storefront_queries_use_indexes_at_representative_scales
cargo test --locked -p rustok-product --test postgres_migrations storefront_queries_use_indexes_at_representative_scales -- --ignored --exact
```

The retained historical runtime result above predates this fixture change;
new exact-head runtime verification is pending.

Suggested commands, intentionally not run by the implementation agent:

```bash
node scripts/verify/verify-index-product-channel-relation-convergence.mjs
node scripts/verify/verify-index-product-channel-relation-freshness.mjs
node scripts/verify/verify-index-product-channel-relation-resolver.mjs
node scripts/verify/verify-index-query-contract.mjs
cargo check -p rustok-product --all-targets
cargo check -p rustok-distribution --features mod-product --all-targets
git diff --check
```

No tests, Node verifiers, Cargo checks, formatting, migrations, PostgreSQL scenarios, workflows, or CI
were executed for the original source-only checkpoint.
