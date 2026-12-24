# rustok-test-utils

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-test-utils` owns shared fixtures, mocks, and test helpers for RusToK workspace tests.

## Responsibilities

- Provide reusable test database setup helpers.
- Provide shared fixtures and builder-style test data factories.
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
- Depends on foundational runtime crates only for shared contracts needed by tests.
- Exists purely for test-time composition and should not absorb production runtime logic.

## Docs

- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)
