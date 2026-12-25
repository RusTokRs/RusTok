# rustok-test-utils

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-test-utils` owns public test-time infrastructure for both built-in and independently authored RusToK modules. It does not require any concrete module runtime, database schema, or module catalog.

## Responsibilities

- Provide reusable test database setup helpers.
- Provide shared platform identity/tenant fixture values; each consumer owns its domain fixtures.
- Generate isolated RSA JWT keyring fixtures under the opt-in `jwt` feature,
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

Add the same RusToK revision as a dev-only dependency in an independent
Cargo project (replace the revision with the SDK revision you use):

```toml
[dev-dependencies]
rustok-test-utils = { git = "https://github.com/RusTokRs/RusTok.git", rev = "<sdk-commit>", default-features = false }
```

The consumer provides its own migration, typed requests, port adapter and
expected results. No stock module needs to be enabled. Add `axum` or `jwt`
only when the corresponding public platform contract is needed. The mock
transaction fallback is a test-only compatibility choice, not commit proof.
This Git-dependency recipe is distinct from publishing separate registry
packages.

## Docs

- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)
