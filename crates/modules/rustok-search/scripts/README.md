# Scripts

This folder stores scripts that are specific to this crate/module.

Rules:
- Keep module-specific verification, migration, generation, or maintenance scripts here.
- Keep cross-platform orchestration scripts in the repository-level `scripts/` folder.
- When script behavior changes public/runtime contracts, update local docs and central docs accordingly.

## External native projection smoke test

From the repository root, run:

```bash
bash crates/modules/rustok-search/scripts/smoke-external-native-source.sh
```

First, the script compiles and tests the classified-ad projection producer in
its own Cargo workspace with no platform patches. Its only RusToK dependency
is `rustok-search-ports`. Use `--data-only` to stop after that check.

The full smoke test links that same producer into an embedded supplier.
It checks that the supplier uses the Search-owned `embedded` adapter, not the
Search engine. The adapter uses Core and SeaORM for host registration and
transaction-aware reads. The host workspace mirrors the platform's Fluent
Cargo patches for its transitive i18n dependencies. The probe runs the real
module registry and Search listener to check registration, event routing,
and duplicate-source rejection. It uses a mock connection by default.

To exercise real projection persistence and public Search execution, pass an
isolated PostgreSQL database with `pg_trgm` available and a role permitted to
create and drop a private test schema:

```bash
RUSTOK_SEARCH_TEST_DATABASE_URL=postgresql://localhost/rustok_search_test \
  bash crates/modules/rustok-search/scripts/smoke-external-native-source.sh --postgres
```

The fixture applies Search migrations, publishes and unpublishes owner records,
replays the same reindex events, and queries the production audience-aware
executor. Settings and Channel use scoped test implementations of the host
ports; the owner publication state and Search data are both read from real
PostgreSQL. This is not an ordinary server install or full deployment test.
