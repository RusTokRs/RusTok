# rustok-test-utils

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-test-utils` owns public test-time infrastructure for both built-in and independently authored RusToK modules. It does not require any concrete module runtime, database schema, or module catalog.

## Responsibilities

- Provide reusable test database setup helpers.
- Provide shared platform identity/tenant fixture values; each consumer owns its domain fixtures.
- Generate isolated RSA JWT key material under the opt-in `jwt` feature,
  without embedded private keys or a production runtime dependency.
- Provide mock event infrastructure and common test helpers.
- Keep cross-module test scaffolding out of production crates.

## Entry points

- `setup_test_db`
- `db::setup_test_db_with_migrations`
- `db::connect_postgres`
- `postgres_fixture::with_postgres_database` and `with_postgres_databases` for supervised single/group ownership and cleanup
  (including direct subprocesses through `PostgresDatabase::spawn_child`)
- `db::create_postgres_database` / `db::drop_postgres_database_if_exists` for explicit ownership-managed operations
- `db::postgres_database_url` / `db::unique_postgres_database_name`
- `db::assert_postgres_table_missing`
- `db::assert_postgres_column_missing` / `db::assert_postgres_column_contract`
- `MockEventBus`
- `fixtures::*`
- `helpers::*`

## Interactions

- Used by domain modules, support crates, and host applications for consistent test setup.
- Depends on foundational contracts only, never concrete module runtimes or storage adapters.
- Exists purely for test-time composition and should not absorb production runtime logic.

## Independent module usage

Check out the pinned RusToK SDK revision next to an independent Cargo project.
Use a dev-only path dependency and repeat its two foundational locale patches:
Cargo does not inherit `[patch.crates-io]` from a dependency's workspace.

```toml
[dev-dependencies]
rustok-test-utils = { path = "../RusTok/crates/utils/rustok-test-utils" }

[patch.crates-io]
fluent-bundle = { path = "../RusTok/crates/utils/fluent-bundle-vendored" }
fluent-syntax = { path = "../RusTok/crates/utils/fluent-syntax-vendored" }
```

The consumer provides its own migration, typed requests, port adapter and
expected results. No stock module needs to be enabled. Add `axum` or `jwt`
only when the corresponding adapter or RSA fixture material is needed.
The [external HTTP fixture](tests/external/axum_consumer.rs) supplies its own
router, request and header/body contracts; the [external key fixture](tests/external/jwt_consumer.rs)
supplies its own claim format and signing library. Both run from separately
resolved Cargo projects. Neither profile selects Translation or the
non-durable event fallback. The dependency check inspects the utility's
direct optional edges even when a foundation library transitively uses
the same package.
Enable `translation` only for a fixture testing the public
`TranslationTargetProvider` contract. Neither default nor strict fixture
profiles activate the Translation target contract. The caller provides
its own resource identities, journal and patch-validation responses.
The caller defines its own key purposes and document format. Defaults reject
unsupported transaction writes. The mock transport additionally validates
both envelope kinds through the registered schema and any active dispatch
fence before recording; malformed, rejected or cancelled admission is not
accepted evidence. The mock reports `InMemory`, never Outbox or
a transactional writer.
Recorder `Debug` reports counts only, without
payloads, tenant/actor/event IDs or blocking on the recorder lock; use
explicit envelope accessors to inspect the full evidence. Only a test deliberately exercising non-durable
publication should add `features = ["test-transport-fallback"]`. A fallback
record can survive rollback; it is not evidence of committed delivery.
`mock_transactional_event_bus()` and `strict_mock_transactional_event_bus()`
always reject unsupported transactional writes, even when Cargo unifies
both compatibility features. Select `mock_non_durable_event_bus()` explicitly
with the utility dev feature only for a non-durable scenario. A caller-owned
strict recorder uses `TransactionalEventBus::new_strict(Arc::new(MockEventTransport::new()))`;
an explicit non-durable recorder uses the feature-gated
`TransactionalEventBus::new_with_test_fallback`. Keep actual commit/rollback proofs on a real transactional
writer. The existing Core `new` constructor remains feature-dependent
while historical non-durable callers migrate.
This external-project SDK checkout recipe is distinct from publishing separate
registry packages. The two locale patches are foundation dependencies, not
stock module implementations; registry packaging/standalone distribution
must account for them separately.

## Docs

- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)
